//! The iPhone that `ohand use` is told by its name in Tailscale. Only its address is
//! saved, so a name that moves to another device later changes nothing.

use std::net::IpAddr;

use super::{
    setup::{unnamed, words::Language},
    way::{self, Iphone, Tailnet},
};
use crate::{
    phone::{Error, Result},
    serve::tailnet,
};

/// Asks Tailscale on this computer only when it is a name.
pub fn find(iphone: &str) -> Result<IpAddr> {
    if let Ok(address) = iphone.parse() {
        return Ok(address);
    }
    if iphone.is_empty() || iphone.contains(['.', ':']) {
        return Err(Error::Invalid(
            "this is no IP address. A name in Tailscale is given without a dot, only the part \
             before the first one"
                .into(),
        ));
    }
    look_up(iphone)
}

#[tokio::main(flavor = "current_thread")]
async fn look_up(name: &str) -> Result<IpAddr> {
    let iphones = match way::iphones(Some(name)).await {
        Tailnet::On(iphones) => iphones,
        Tailnet::Off => {
            return Err(Error::Invalid(
                "Tailscale is off on this computer, so the name cannot be looked up. Turn it on, \
                 or give the iPhone's address"
                    .into(),
            ));
        }
        Tailnet::Unclear => {
            return Err(Error::Invalid(
                "Tailscale did not give a clear answer for that name. Check the iPhone's \
                 address in Tailscale and give it to `ohand use`"
                    .into(),
            ));
        }
        Tailnet::Unknown => {
            return Err(Error::Invalid(
                "Tailscale on this computer does not answer, so the name cannot be looked up. \
                 Give the iPhone's address"
                    .into(),
            ));
        }
    };
    select(&iphones, name)
}

/// An offline phone or one shared by somebody else still makes a name ambiguous.
/// Never use the order of the list to choose, even when the name is a number.
fn select(iphones: &[Iphone], name: &str) -> Result<IpAddr> {
    let matches = iphones
        .iter()
        .filter(|iphone| iphone.name.eq_ignore_ascii_case(name))
        .collect::<Vec<_>>();
    match &matches[..] {
        [] => Err(Error::Invalid(nobody(
            iphones,
            name,
            Language::of_this_computer(),
        ))),
        [only] if tailnet::in_range(only.address) => Ok(only.address),
        [_] => Err(Error::Invalid(
            "this device has no usable Tailscale address. Check its address in Tailscale".into(),
        )),
        several => Err(Error::Invalid(format!(
            "{} devices in Tailscale have this name. Nothing was saved. Run `ohand use` with \
             the address shown in Tailscale for the iPhone you want",
            several.len()
        ))),
    }
}

fn nobody(iphones: &[Iphone], name: &str, language: Language) -> String {
    let own = iphones.iter().filter(|iphone| iphone.is_own);
    // An unnamed phone has its address in the name field. Keep it out of errors.
    if own.clone().any(unnamed) {
        return match language {
            Language::English => "No iPhone matches that name. Some have no name. Use the address shown in Tailscale with `ohand use`.",
            Language::Korean => "그 이름의 아이폰을 찾지 못했습니다. 이름이 없는 아이폰이 있습니다. Tailscale에 표시된 주소를 `ohand use`에 입력하세요.",
        }.into();
    }
    let own: Vec<_> = own.map(|iphone| iphone.name.as_str()).collect();
    let there = match &own[..] {
        [] => "None of yours is in Tailscale".to_owned(),
        own => format!("Yours are: {}", own.join(", ")),
    };
    format!(
        "no iPhone in Tailscale has the name {name:?}. {there}. Check the name or give the iPhone's Tailscale address"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iphone(name: &str, end: u8, online: bool, is_own: bool) -> Iphone {
        Iphone {
            name: name.into(),
            address: [100, 64, 0, end].into(),
            online,
            is_own,
        }
    }

    #[test]
    fn only_one_whole_name_selects_an_iphone() {
        let all = [
            iphone("phone", 1, true, true),
            iphone("Phone", 2, false, true),
            iphone("phone", 3, true, false),
            iphone("phone-1", 4, false, true),
            iphone("2", 5, true, true),
        ];
        assert_eq!(select(&all, "PHONE-1").unwrap(), all[3].address);
        assert_eq!(select(&all, "2").unwrap(), all[4].address);
        assert_eq!(find("100.64.0.1").unwrap(), all[0].address);
        for (name, why) in [
            ("PHONE", "3 devices"),
            ("phon", "no iPhone"),
            ("1", "no iPhone"),
        ] {
            let error = select(&all, name).unwrap_err().to_string();
            assert!(error.contains(why) && error.contains("address"), "{error}");
            assert!(!error.contains("100.64."), "{error}");
        }
        let said = nobody(&all[2..4], "x", Language::English);
        assert!(said.contains("Yours are: phone-1"), "{said}");
    }

    #[test]
    fn a_name_cannot_point_outside_the_tailnet_or_at_a_reserved_address() {
        let mut phone = iphone("mine", 1, true, true);
        for address in ["192.0.2.1", "100.100.100.100"] {
            phone.address = address.parse().unwrap();
            let error = select(std::slice::from_ref(&phone), "mine").unwrap_err();
            assert!(!error.to_string().contains(address));
        }
    }

    #[test]
    fn a_name_error_omits_unnamed_addresses_in_both_languages() {
        let mut phone = iphone("", 1, true, true);
        let address = phone.address.to_string();
        for name in ["", &address] {
            phone.name = name.into();
            let all = [phone.clone(), iphone("other", 2, false, true)];
            for language in [Language::English, Language::Korean] {
                let message = nobody(&all, "absent", language);
                assert!(message.contains("ohand use"));
                assert!(message.contains(match language {
                    Language::English => "Some have no name",
                    Language::Korean => "이름이 없는",
                }));
                assert!(!message.contains(&address));
            }
        }
    }
}
