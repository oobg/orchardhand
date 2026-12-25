//! The password of an entry that the owner allowed. It only goes into a field that the
//! iPhone marks as one for a password, and what the field holds is never read back.

use zeroize::Zeroizing;

use super::{typing::check_length, *};
use crate::{control::tree::PasswordField, vault::Secret};

/// Whether there is a keyboard on the screen, and which one, if its letters say so.
type OnScreen = Option<Option<Layout>>;

impl<C: Connect> Worker<C> {
    /// Waits for the one password field on the screen, which has to have the keyboard. Nothing
    /// is sent, but the keyboard on the screen comes back.
    pub(super) async fn find_password_field(
        &mut self,
        expect: &Expect,
    ) -> Result<(PasswordField, Option<Layout>), Reason> {
        self.is_settled()?;
        self.may_show()?;
        self.check_front(expect).await?;
        self.release().await;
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
        let lost = || Reason::Phone(Fault::Lost("not connected".into()));
        let reading = self.device.as_mut().ok_or_else(lost)?.read_tree(quick);
        let tree = self.wait_for_tree(reading).await?;
        let tree = tree.ok_or(Reason::KeyboardUnknown)?;
        let field = tree.password_field()?;
        Ok((field, tree.has_keys().then(|| tree.keyboard())))
    }

    /// Types it key by key, once. Nothing here is tried again: a part of it may be there.
    pub(super) async fn type_password(
        &mut self,
        expect: &Expect,
        secret: Secret,
        submit: bool,
    ) -> Result<Report, Reason> {
        let (wanted, keyboard) = self.find_password_field(expect).await?;
        let strokes: Zeroizing<Vec<Stroke>> = keys::for_password(secret.chars(), keyboard)?;
        drop(secret);
        check_length(&strokes, &self.limits, self.deadline)?;
        let known = self.arm_keys(expect).await?;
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
        self.press_all(expect, &strokes, Some(known)).await?;
        drop(strokes);
        let report = self.aftermath(expect, None, After::Front).await?;
        if !submit || report.outcome != Outcome::Sent {
            return Ok(report);
        }
        if report.front_changed != Some(false) {
            return Err(Reason::ReturnHeldBack);
        }
        self.press_all(expect, &[Stroke::RETURN], None).await?;
        self.aftermath(expect, None, After::Front).await
    }
}

const NO_KEYBOARD: &str = "the password field does not have the keyboard; tap it first";
