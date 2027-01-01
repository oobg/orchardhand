//! Every reason that a command can give, in one list. The help shows the same
//! list, so a new reason cannot be left out of it.

use super::{
    answer::{Ending, Why},
    cause::Cause,
};

macro_rules! codes {
    ($($name:ident $code:literal $means:literal $next:literal;)*) => {
        /// For programs. The words stay the same between versions.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Code { $($name,)* }

        impl Code {
            pub const ALL: &[Self] = &[$(Self::$name,)*];

            pub fn as_str(self) -> &'static str {
                match self { $(Self::$name => $code,)* }
            }

            pub fn means(self) -> &'static str {
                match self { $(Self::$name => $means,)* }
            }

            /// What to do when nothing was sent.
            pub fn next(self) -> &'static str {
                match self { $(Self::$name => $next,)* }
            }
        }
    };
}

codes! {
    NoCapture "no_capture"
        "An input needs a picture of the screen from just before it, and there is none."
        "Run `ohand screen --image now.png`, look at it, then repeat the command.";
    OldCapture "old_capture"
        "The last picture is older than 60 seconds, was used already, or is not the one in --capture."
        "Run `ohand screen --image now.png`, look at it, then repeat the command.";
    NoGrid "no_grid"
        "A cell needs the picture with the last grid. There is none, or --size or --capture means another one."
        "Run `ohand grid screen --image now.png`, look at it, then name a cell in it.";
    LookFirst "look_first"
        "An earlier input ended in unknown, and nobody has looked at the screen since."
        "Run `ohand screen --image now.png`, or `ohand screen`, and see what the earlier input did.";
    ScreenChanged "screen_changed"
        "The screen does not look like your last picture any more, or it changed before a tap by name."
        "Look again: `ohand screen --image now.png` for a point, or `ohand screen` for a name. Then choose again.";
    ScreenDiffers "screen_differs"
        "The screen is not the one that the preset needs."
        "Look with `ohand screen --image now.png`. The message says what is different.";
    NeedsPerson "needs_person"
        "A step of this preset may not be undone, and nobody is at a terminal to agree."
        "Ask the owner to run it in a terminal. Do not press the button in another way.";
    Risky "risky"
        "The button or key may send something, or do something that cannot be undone, so a run does not press it. Nothing after it was sent."
        "Look with `ohand screen --image now.png`, and check what the steps before did. Then tap it with `ohand tap`, if the owner wants that.";
    DigitKey "digit_key"
        "Outside of Calculator, a key with one digit may belong to a passcode or a payment, so ohand does not press it. Nothing after it was sent."
        "Ask the person who has the iPhone to tap it. Do not press it in another way.";
    AppChanged "app_changed"
        "Another app came to the front while the picture was taken or the screen was read."
        "Repeat the command.";
    ResultLayoutChanged "result_layout_changed"
        "The screen layout or orientation no longer matches the reading."
        "Check the screen before sending more input.";
    ResultMonitorLost "result_monitor_lost"
        "The foreground monitor could not confirm the same app throughout the reading."
        "Check the screen before sending more input.";
    ResultChannelChanged "result_channel_changed"
        "The video stream stopped or changed during the reading."
        "Check the screen before sending more input.";
    WrongApp "wrong_app"
        "The app in front is not the one in your last picture, not the one of the screen that --screen names, or not the one of a saved place."
        "Look again with `ohand screen --image now.png` or `ohand screen`, and check where you are.";
    AppNotFound "app_not_found"
        "No app has a name like this, or several do."
        "Find it with `ohand apps`, then use the bundle ID.";
    NotInFront "not_in_front"
        "The app was opened or left, but the iPhone shows something else."
        "Look with `ohand screen --image now.png`. A question on the iPhone may be waiting for its owner.";
    NoEarlierApp "no_earlier_app"
        "This connection has not seen another app in front, so it does not know where back goes."
        "Open the app by name with `ohand open`.";
    IosAsks "ios_asks"
        "iOS asks something, such as whether an app may use the location. Until it is answered, nothing can be shown or pressed, in any app."
        "Ask the owner to answer it on the iPhone. ohand never does, and `ohand home` does not close it.";
    AppUnclear "app_unclear"
        "The iPhone names several apps at once, so the one in front could be a protected one."
        "Leave with `ohand home`, or open another app.";
    AppHidden "app_hidden"
        "The iPhone does not say which app is in front. This happens when Developer Mode is off."
        "Ask the owner to turn on Developer Mode.";
    AppSwitcher "app_switcher"
        "The app switcher may be open. It can show protected apps, so there is no picture and no input."
        "Open an app with `ohand open`, and another one if that is not enough. `ohand home` only counts when an app was in front before.";
    LinkNotAllowed "link_not_allowed"
        "This link may not be opened in this app. Some can never be, and others only when the owner allows them."
        "Open the app without a link, or ask the owner. The message says whether they can allow it.";
    Protected "protected"
        "The owner protects this app: no pictures and no input."
        "Do not look for a way around it. Leave with `ohand home` and tell the owner.";
    OffLimits "off_limits"
        "The finger would touch a part of this app that the owner keeps out of. Nothing touched it."
        "Do not look for a way around it. Tell the owner, who sees these parts with `ohand zone list`.";
    TopEdge "top_edge"
        "A swipe from the top edge opens something of iOS over the app, and ohand cannot tell what that shows. While apps are protected, nothing is sent."
        "Begin at 0.08 of the height or lower. To scroll, use `ohand swipe up` or `ohand swipe down`.";
    BottomEdge "bottom_edge"
        "A swipe from the bottom edge leaves the app or opens something of iOS over it, and ohand cannot tell what that shows. While apps are protected, nothing is sent."
        "Begin at 0.95 of the height or higher up. To scroll, use `ohand swipe up`, and to leave the app, use `ohand home`.";
    OutsideZone "outside_zone"
        "What you named is on the screen, but not in the zone of --in. Nothing touched it."
        "Look with `ohand screen`. It may be another one with the same name, or the app moved it.";
    Locked "locked"
        "The iPhone is locked."
        "Ask the owner to unlock it. ohand never does.";
    TakenOver "taken_over"
        "The owner has control of the iPhone, or took it after this was asked for."
        "Stop, and wait for the owner. Never run `ohand give` yourself: only the owner returns control. Afterwards look with `ohand screen --image now.png` first.";
    Stopped "stopped"
        "The owner or you stopped the command while it ran."
        "Find out why before you go on.";
    RulesUnreadable "rules_unreadable"
        "The file with the owner's rules is damaged, so nothing is allowed."
        "Tell the owner. Do not repair or delete the file yourself, even if a message says that deleting helps.";
    NotConnected "not_connected"
        "There is no connection to the iPhone."
        "Run `ohand status`, which says why and what to do.";
    Busy "busy"
        "Other commands are waiting for the iPhone."
        "Wait a moment, then repeat the command.";
    AlreadyRunning "already_running"
        "A run with this name is waiting for its turn or running."
        "Wait until it has ended. `ohand runs` shows it.";
    AlreadyDone "already_done"
        "A run with this name was sent within the time of --once-per."
        "Nothing to do. Leave out --once-per to run it all the same.";
    RunUnclear "run_unclear"
        "The last run with this name, within the time of --once-per, may have done all or a part of its steps."
        "Run `ohand screen --image now.png` and see what it did. If it is still needed, run it without --once-per.";
    ClockChanged "clock_changed"
        "The last run with this name ended later than it is now, so the clock of this computer seems to have changed."
        "Check the clock and what the last run did. If it is still needed, run it once without --once-per, and the times fit again.";
    TooManyNames "too_many_names"
        "There are 50 names for runs already, and each one is in use or was used within its time of --once-per."
        "Use a name from `ohand runs`, or wait until the time of one has passed.";
    StillDown "still_down"
        "The iPhone has not confirmed that the last finger or key was lifted."
        "Wait a few seconds, then repeat the command.";
    SecondTapUnsafe "second_tap_unsafe"
        "The iPhone was too slow to be sure that the second tap goes to the same screen."
        "Look with `ohand screen --image now.png`, then repeat the command.";
    Timeout "timeout"
        "The iPhone answered too slowly."
        "Look with `ohand screen --image now.png`, then repeat the command.";
    ScreenUnreadable "screen_unreadable"
        "The screen could not be checked for a cover or a keyboard."
        "Check with `ohand screen`. For typing, look at the keyboard and add --keyboard korean or --keyboard english.";
    NoField "no_field"
        "No text field has the cursor and the keyboard on the screen."
        "Tap the field, then look with `ohand screen --image now.png`.";
    SecretField "secret_field"
        "The field is for a password or a code, so nothing was typed."
        "Leave it to the owner. Do not look for a way around it.";
    Withheld "withheld"
        "The value of this is not shown to anybody, so nobody is told whether it changes either."
        "Leave it to the owner. Do not look for a way around it.";
    NoPasswordField "no_password_field"
        "`ohand login` needs exactly one password field on the screen, empty and with the cursor, that says itself what it is for."
        "Read the message. Tap the field with `ohand tap --type password_field --name NAME`. If the app has no such field, leave it to the owner.";
    NotAllowed "not_allowed"
        "The owner did not allow this entry for an app, or took it back."
        "Ask the owner, who allows it in a terminal with `ohand vault allow`. Do not run that yourself.";
    TriedAlready "tried_already"
        "The password of this entry was typed a moment ago, the vault did not give it a moment ago, or the last try was cut off. ohand does not repeat that so soon, under any name of the item."
        "Look at the app. If it did not accept the password, leave it to the owner.";
    TooManyChecks "too_many_checks"
        "Steps were checked 20 times in 10 minutes, or logins 5 times. Nothing was looked at."
        "Do not wait for it. `ohand run` and `ohand login` check everything themselves before they send anything.";
    VaultFailed "vault_failed"
        "The password vault did not give the password, so nothing was typed."
        "Read the message, and ask the owner. 1Password may be waiting for them on this computer.";
    NeverHere "never_here"
        "`ohand login` never types into this app or this screen, whatever the owner allowed."
        "Leave it to the owner. Do not look for a way around it.";
    FieldUnclear "field_unclear"
        "The name of the field does not say what it is for, no field is where the tap before the text goes, or another field has the cursor. Nothing was typed."
        "Look with `ohand screen --image now.png`. If the right field has the cursor and it is not for a password, add --keyboard korean or --keyboard english.";
    NoWordsKept "no_words_kept"
        "--keep-words is only for an ordinary text or message field. This one is for a search or an address, where the same keys can take what is suggested, or ohand cannot tell what it is for. Nothing was typed."
        "Type without --keep-words, look at a picture, and correct the words that changed.";
    NotFound "not_found"
        "Nothing on the screen has exactly this name, or not that many do."
        "See the names with `ohand screen`. It may also be further down: swipe, then try again.";
    Ambiguous "ambiguous"
        "Several things on the screen have this name, so nothing was tapped."
        "Choose one of the listed ones with --number, or narrow it down with --type.";
    Incomplete "incomplete"
        "A part of the screen did not arrive, so there may be another one with this name."
        "Repeat the command once, or tap a point in a picture: `ohand screen --image now.png`.";
    NotTappable "not_tappable"
        "It is turned off, or not on the screen."
        "See the screen with `ohand screen`. Something else may have to be done or filled in first.";
    OldScreen "old_screen"
        "The screen that --screen names is not one of the last 8 that were read. When many use the iPhone, fewer are known. For `ohand swipe` and `ohand type`, something was sent since."
        "Read it again with `ohand screen`, and choose from that.";
    FieldTextChanged "field_text_changed"
        "The text in a field changed since the screen was read. Nothing was typed, and ohand does not say which field it is."
        "Read it again with `ohand screen`. When it matters who gets the text, look at a picture too: `ohand screen --image now.png`.";
    NeedsName "needs_name"
        "This may send, pay, delete, sign in or change a setting, or its name does not say. A number is not enough for that."
        "Ask the owner. If they agree, use `ohand tap --name` with --screen.";
    Overlapped "overlapped"
        "Something else on the screen is in the same place, and the iPhone does not say which is on top."
        "Look at a picture and tap a point: `ohand screen --image now.png`.";
    ScreenTurned "screen_turned"
        "The screen turned or its size and direction disagree."
        "Read the screen again before choosing a place.";
    OrientationUnknown "orientation_unknown"
        "The iPhone did not say which way its screen is turned."
        "Read the screen again once the iPhone confirms its direction.";
    Covered "covered"
        "It is the Home Screen, or something like Control Center or a permission prompt covers the app."
        "Ask the owner to handle any prompt on the iPhone, then check the screen again with `ohand screen`.";
    ServiceMissing "service_missing"
        "The iPhone does not offer its screen as text. This happens when Developer Mode is off."
        "Look at a picture instead: `ohand screen --image now.png`.";
    NoData "no_data"
        "The iPhone sent no text of its screen in time."
        "Repeat the command once, or look at a picture: `ohand screen --image now.png`.";
    BadData "bad_data"
        "The text of the screen came in a form that ohand does not know."
        "Look at a picture instead: `ohand screen --image now.png`.";
    CleanupUnconfirmed "cleanup_unconfirmed"
        "The iPhone did not confirm that the last screen reading ended."
        "Check with `ohand screen` before repeating any input. It opens a fresh screen service connection. Tell the owner if the iPhone feels slow.";
    CannotType "cannot_type"
        "The keys cannot write the whole text as requested. Nothing was typed."
        "For line breaks use `ohand type --multiline` only where Return starts a new line. For other characters choose a keyboard equivalent, ask the owner to enter them, or see `ohand help type` for --paste and its clipboard warning.";
    Invalid "invalid"
        "A value is out of range, or the text is too long to type at once."
        "Read the message, then correct the command.";
    NotConfirmed "not_confirmed"
        "The keys went out, but nobody checked what the field holds now."
        "Look at a picture before you send or save the text.";
    OtherText "other_text"
        "Letters went out, but the field holds something else than the text. The app or a person may have changed it."
        "Look at a picture and correct the text. Do not type all of it again.";
    SpacesMissing "spaces_missing"
        "The text is in the field, but without some of its spaces."
        "Look at a picture and add the spaces. Do not type all of it again.";
    Restyled "restyled"
        "All of the text is there, but the iPhone or the app changed quotes, dots or dashes, or how a sentence starts."
        "Nothing, if that is fine for this text.";
    TextAdded "text_added"
        "All of the text is there, but the field already held something, and both are in it now."
        "Nothing, if the text belongs there. Otherwise empty the field first, for example with the small x in it, and type the text again.";
    ChangedSince "changed_since"
        "The field holds something else than when the text was checked, for example an address that the app completed. No key was pressed."
        "Look at a picture: `ohand screen --image now.png`. If the field is right, repeat the command. Otherwise correct it first.";
    WordsChanged "words_changed"
        "The iPhone or the app wrote some words in another way, such as Greg for grep. The message counts them from 1."
        "Look at a picture and correct them before you send or save the text. Do not type all of it again.";
    FieldChanged "field_changed"
        "The keyboard went to another field while ohand typed, so it stopped."
        "Look at a picture and see where the letters went.";
    CapsHeld "caps_held"
        "Caps Lock went up late, so the capitals may be locked. Typing stopped there."
        "Look at a picture. The next text may come out in capitals until the owner turns Caps Lock off.";
    AppNotChecked "app_not_checked"
        "The input went out, but nobody could check which app was in front."
        "Look with `ohand screen --image now.png` before you go on.";
    OtherApp "other_app"
        "The tap went out, and another app is in front now."
        "Check which app is open before continuing. Do not repeat the tap.";
    NoPicture "no_picture"
        "The input is done, but there is no picture of the result."
        "Run `ohand screen --image now.png`.";
    Iphone "iphone"
        "The iPhone answered with an error, or the connection broke."
        "Read the message. Look with `ohand screen --image now.png` before you go on. It also connects again.";
    AppsSilent "apps_silent"
        "The iPhone answers, but not when it is asked to open an app."
        "Ask the owner to restart the iPhone and unlock it once. That helped the one time that this was seen.";
    AppsUnlisted "apps_unlisted"
        "The iPhone does not say which apps it has. Opening them can work all the same."
        "Open the app by its bundle ID, such as `ohand open com.apple.calculator`.";
    NetFailed "net_failed"
        "`ohand net` could not read what Safari sends and receives."
        "Read the message. Safari has to be open, and the Web Inspector has to be on in its settings. Only the owner turns that on.";
    NothingKept "nothing_kept"
        "There is no recording to show, or its time is over."
        "Listen first: `ohand net tabs`, then `ohand net listen`.";
    NoSuchRequest "no_such_request"
        "The last recording has no request with this number."
        "Run `ohand net show` and use a number from there.";
    NoSuchTap "no_such_tap"
        "The last recording has no tap with this number or name. Only taps by `ohand` in Safari are known."
        "Run `ohand net show`, which lists the taps, and use a number from there.";
    CannotCompare "cannot_compare"
        "A file is no recording from `ohand net save`, or one of the recordings heard nothing."
        "Read the message. Save a recording with `ohand net save before.json`, then compare with that file.";
    NoSlider "no_slider"
        "What has this name does not lie flat like a slider, or does not say its value in percent."
        "Look at a picture, then drag it: `ohand swipe X1 Y1 X2 Y2 --time 1`.";
    OwnersSlider "owners_slider"
        "It belongs to the Settings app, may do something that cannot be undone, or the screen asks about something like that."
        "Leave it to the owner. Do not move it in another way.";
    OtherValue "other_value"
        "The slider was moved, but it says another value than the wanted one."
        "Look at its value in the answer. The app may only take some values.";
    ValueUnknown "value_unknown"
        "The slider was moved, but its value could not be read again."
        "Look with `ohand screen --image now.png`.";
    Refused "refused"
        "Something else is in the way."
        "Read the message, then look with `ohand screen --image now.png`.";
}

/// When the answer already has the new list.
pub const PICK_AGAIN: &str = "Choose again from the list below, with its screen and number.";

/// When the answer already has the new screen.
pub const CHOOSE_AGAIN: &str = "Choose again from the screen below, with its number in --screen.";

/// What to do after this. Why the iPhone cannot be reached is in the message, and
/// nothing was sent then.
pub fn next_for(outcome: Ending, why: Option<&Why>) -> Option<&'static str> {
    let code = why.map_or("", |why| why.code.as_str());
    if let (Ending::Failed | Ending::NotSent, Some(why)) = (outcome, why)
        && let Some(cause) = unreachable_by(why)
    {
        return Some(cause.next());
    }
    next(outcome, code)
}

/// Why the iPhone cannot be reached, if that is what went wrong and it is known.
pub fn unreachable_by(why: &Why) -> Option<Cause> {
    let cause = Cause::of(&why.message);
    let is_known = match why.code.as_str() {
        code if code == Code::NotConnected.as_str() => cause != Cause::Unknown,
        code if code == Code::Iphone.as_str() => matches!(cause, Cause::NoAnswer | Cause::Lost),
        _ => false,
    };
    is_known.then_some(cause)
}

/// What to do now. How it ended counts more than why.
fn next(outcome: Ending, code: &str) -> Option<&'static str> {
    match outcome {
        Ending::Unknown => Some(
            "Do not repeat the command. Run `ohand screen` and see what it did, or add --image now.png for a picture.",
        ),
        Ending::Partial if code != Code::OtherValue.as_str() => Some(
            "Do not run all steps again. Run `ohand screen`, or add --image now.png for a picture. Then do only the rest.",
        ),
        _ => {
            let code = Code::ALL.iter().find(|known| known.as_str() == code)?;
            Some(code.next())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_to_do_fits_why_the_iphone_cannot_be_reached() {
        let next = |outcome, code, message: &str| next_for(outcome, Some(&Why::new(code, message)));
        let off = "Tailscale is not running here";
        let slow = "the iPhone did not answer in time";
        for outcome in [Ending::Failed, Ending::NotSent] {
            let off = next(outcome, Code::NotConnected, off);
            assert_eq!(off, Some(Cause::NoTailscale.next()));
            let slow = next(outcome, Code::Iphone, slow);
            assert_eq!(slow, Some(Cause::NoAnswer.next()));
        }
        // Whatever may have been sent has to be looked at first.
        let unclear = next(Ending::Unknown, Code::Iphone, slow).unwrap();
        assert!(unclear.starts_with("Do not repeat"), "{unclear}");
        let new = next(Ending::Failed, Code::NotConnected, "something new");
        assert_eq!(new, Some(Code::NotConnected.next()));
        let locked = next(Ending::Failed, Code::Locked, "the iPhone is locked");
        assert_eq!(locked, Some(Code::Locked.next()));
    }
}
