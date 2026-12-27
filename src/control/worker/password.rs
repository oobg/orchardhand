//! The password of an entry that the owner allowed. It only goes into a field that the
//! iPhone marks as one for a password, and what the field holds is never read back.

use zeroize::Zeroizing;

use super::{
    typing::{Continuity, check_length},
    *,
};
use crate::{
    control::tree::{PasswordField, RawTree},
    vault::Secret,
};

/// Whether there is a keyboard on the screen, and which one, if its letters say so.
type OnScreen = Option<Option<Layout>>;

impl<C: Connect> Worker<C> {
    /// Waits for the one password field on the screen, which has to have the keyboard. Nothing
    /// is sent, but the keyboard on the screen comes back.
    pub(super) async fn find_password_field(
        &mut self,
        expect: &Expect,
    ) -> Result<(PasswordField, Option<Layout>), Reason> {
        self.prepare_password_field(expect).await?;
        self.wait_for_password_field(expect).await
    }

    async fn prepare_password_field(&mut self, expect: &Expect) -> Result<(), Reason> {
        self.is_settled()?;
        self.may_show()?;
        self.check_front(expect).await?;
        self.release().await;
        Ok(())
    }

    async fn wait_for_password_field(
        &mut self,
        expect: &Expect,
    ) -> Result<(PasswordField, Option<Layout>), Reason> {
        let until = Instant::now() + self.limits.settle;
        loop {
            let found = self.read_password_field(false).await;
            match found {
                // Not a screen that another app has just left.
                Ok((_, None)) if Instant::now() < until => {}
                Ok((field, keys)) => {
                    self.check_front(expect).await?;
                    let keyboard = keys.ok_or(Reason::PasswordField(NO_KEYBOARD))?;
                    return Ok((field, keyboard));
                }
                Err(reason @ Reason::NoScreen(_)) => return Err(reason),
                Err(reason) if reason.is_final() || Instant::now() >= until => {
                    self.check_front(expect).await?;
                    return Err(reason);
                }
                Err(_) => {}
            }
            self.hold(NOTICE).await?;
        }
    }

    /// The field, and which keyboard is on the screen, if there is one.
    async fn read_password_field(
        &mut self,
        quick: bool,
    ) -> Result<(PasswordField, OnScreen), Reason> {
        let tree = self.read_for_password(quick).await?;
        let field = tree.password_field()?;
        let keyboard = tree.keyboard_for_password()?;
        Ok((field, tree.has_keys().then_some(keyboard)))
    }

    async fn read_for_password(&mut self, quick: bool) -> Result<RawTree, Reason> {
        let lost = || Reason::Phone(Fault::Lost("not connected".into()));
        let reading = self.device.as_mut().ok_or_else(lost)?.read_tree(quick);
        let tree = self.wait_for_tree(reading).await?;
        tree.ok_or(Reason::KeyboardUnknown)
    }

    /// Types it key by key, once. Nothing here is tried again: a part of it may be there.
    /// After every few keys the field is read again, and nothing more goes out when it is
    /// not the same any more.
    pub(super) async fn type_password(
        &mut self,
        expect: &Expect,
        secret: Secret,
        submit: bool,
    ) -> Result<Report, Reason> {
        // Start the history after the viewer's listener closes, before reading the field.
        self.prepare_password_field(expect).await?;
        let initial = self.text_start();
        let (wanted, keyboard) = self.wait_for_password_field(expect).await?;
        let strokes: Zeroizing<Vec<Stroke>> = keys::for_password(secret.chars(), keyboard)?;
        drop(secret);
        let groups = strokes.chunks(group_size(strokes.len()));
        let readings = READING * (groups.len() as u32 + 1);
        let until = self.deadline.checked_sub(readings);
        check_length(&strokes, &self.limits, until.unwrap_or_else(Instant::now))?;
        let mut history = self.text_continuity(initial)?;
        history.stop_on_doubt = true;
        let mut continuity = Some(history);
        let mut known = self.arm_keys(expect).await?;
        // The keyboard may have gone to another field until now.
        let now = match self.read_password_field(true).await {
            Ok((field, _)) if field == wanted => Ok(()),
            Ok(_) => Err(Reason::FieldChanged),
            Err(reason) => Err(reason),
        };
        if let Err(reason) = now {
            self.release().await;
            return Err(reason);
        }
        let mut was_filled = false;
        for group in groups {
            // This also waits until the iPhone has written them.
            self.press_password(expect, group, Some(known), &mut continuity)
                .await?;
            known = Instant::now();
            self.check_front(expect).await?;
            was_filled = self.is_still_in(&wanted, was_filled).await?;
        }
        if submit {
            self.press_password(expect, &[Stroke::RETURN], None, &mut continuity)
                .await?;
        }
        self.aftermath(expect, None, After::Front).await
    }

    /// Another app that is still there is the better reason.
    async fn press_password(
        &mut self,
        expect: &Expect,
        strokes: &[Stroke],
        known: Option<Instant>,
        continuity: &mut Option<Continuity>,
    ) -> Result<(), Reason> {
        let pressed = self
            .press_sequence(expect, strokes, known, continuity)
            .await;
        if pressed == Err(Reason::Interrupted) {
            self.still_wanted()?;
            if let Some(heard) = self.news() {
                self.judge(heard.front, expect)?;
            }
        }
        pressed
    }

    /// Fails unless the cursor is still in this password field. Gives whether the field holds
    /// something, and `was_filled` says whether it did before.
    async fn is_still_in(
        &mut self,
        wanted: &PasswordField,
        was_filled: bool,
    ) -> Result<bool, Reason> {
        let until = Instant::now() + self.limits.settle;
        loop {
            let tree = self.read_for_password(true).await;
            let found = tree.and_then(|tree| tree.password_field_with_keys());
            match found {
                // One that is empty again is a new one.
                Ok(now) if now.is_same(wanted) && (now.is_filled || !was_filled) => {
                    return Ok(now.is_filled);
                }
                Ok(_) | Err(Reason::PasswordField(_)) => return Err(Reason::FieldChanged),
                // This reading says nothing about the field, but the next one may.
                Err(Reason::KeyboardUnknown | Reason::Incomplete) if Instant::now() < until => {}
                Err(reason) => return Err(reason),
            }
            self.hold(NOTICE).await?;
        }
    }
}

/// So many keys go out between two readings of the field. For a long password there are more,
/// because one reading takes the iPhone one to two seconds.
fn group_size(keys: usize) -> usize {
    const SMALLEST: usize = 5;
    const MOST_GROUPS: usize = 12;
    keys.div_ceil(MOST_GROUPS).max(SMALLEST)
}

/// About as long as one of these readings takes.
const READING: Duration = Duration::from_secs(2);

const NO_KEYBOARD: &str = "the password field does not have the keyboard; tap it first";

#[cfg(test)]
mod tests {
    use super::group_size;

    #[test]
    fn a_password_goes_out_in_a_few_small_groups() {
        for (keys, size, groups) in [(1, 5, 1), (20, 5, 4), (60, 5, 12), (256, 22, 12)] {
            assert_eq!(group_size(keys), size);
            assert_eq!(keys.div_ceil(size), groups);
        }
    }
}
