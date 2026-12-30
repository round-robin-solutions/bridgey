//! Asks the person for their own password (or fingerprint) before a change to their list of devices, through polkit and
//! the desktop's own dialog. The action, `in.roundrobin.bridgey.account`, comes with the packages
//! (data/in.roundrobin.bridgey.policy). Bridgey never sees what is typed, and gains no rights from the answer.

use std::collections::HashMap;

use zbus::zvariant::Value;

const ACTION: &str = "in.roundrobin.bridgey.account";
/// polkit's AllowUserInteraction.
const MAY_ASK: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unlock {
    Yes,
    /// Cancelled, or a wrong password.
    No,
    /// Nothing here can ask: no polkit, no dialog on this desktop, or Bridgey was not installed from its package.
    Unavailable,
}

#[zbus::proxy(interface = "org.freedesktop.PolicyKit1.Authority", default_service = "org.freedesktop.PolicyKit1", default_path = "/org/freedesktop/PolicyKit1/Authority")]
trait Authority {
    fn check_authorization(
        &self,
        subject: &(&str, HashMap<&str, Value<'_>>),
        action_id: &str,
        details: HashMap<&str, &str>,
        flags: u32,
        cancellation_id: &str,
    ) -> zbus::Result<(bool, bool, HashMap<String, String>)>;
}

/// polkit's answer: authorised, whether it would still have to ask, and its details.
fn read(authorised: bool, challenge: bool, details: &HashMap<String, String>) -> Unlock {
    if authorised {
        Unlock::Yes
    } else if challenge && !details.contains_key("polkit.dismissed") {
        // It wanted to ask and there was no dialog to do it.
        Unlock::Unavailable
    } else {
        Unlock::No
    }
}

pub async fn ask() -> Unlock {
    let answer = async {
        let conn = zbus::Connection::system().await?;
        let me = conn.unique_name().map(|n| n.to_string()).unwrap_or_default();
        let subject = ("system-bus-name", HashMap::from([("name", Value::from(me))]));
        AuthorityProxy::new(&conn).await?.check_authorization(&subject, ACTION, HashMap::new(), MAY_ASK, "").await
    };
    match answer.await {
        Ok((authorised, challenge, details)) => read(authorised, challenge, &details),
        // No polkit on the bus, or it does not know the action.
        Err(_) => Unlock::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_real_yes_unlocks() {
        let dismissed = HashMap::from([("polkit.dismissed".to_string(), "true".to_string())]);
        assert_eq!(read(true, false, &HashMap::new()), Unlock::Yes);
        assert_eq!(read(false, false, &HashMap::new()), Unlock::No);
        assert_eq!(read(false, true, &dismissed), Unlock::No);
        assert_eq!(read(false, true, &HashMap::new()), Unlock::Unavailable);
    }

    #[test]
    fn the_packages_carry_the_action() {
        assert!(include_str!("../../data/in.roundrobin.bridgey.policy").contains(&format!("<action id=\"{ACTION}\">")));
        assert!(include_str!("../../packaging/packages.sh").contains("polkit-1/actions/in.roundrobin.bridgey.policy"));
    }
}
