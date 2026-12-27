// SPDX-License-Identifier: GPL-3.0-only
//! The account's notification rules, for every device: read from the server when they are shown and
//! right before each change. The library's own copy starts as the defaults when it has none, so it
//! can't tell a rule that is so from one it doesn't know.

use matrix_sdk::ruma::api::client::push::{get_pushrules_all, set_pushrule_actions, set_pushrule_enabled};
use matrix_sdk::ruma::push::{Action, PredefinedContentRuleId, PredefinedOverrideRuleId, PredefinedUnderrideRuleId, RuleKind, Ruleset, SoundTweakValue, Tweak};
use matrix_sdk::{Client, HttpError};

use super::whole::{patience, why, ONE_AT_A_TIME};
use crate::i18n::{f, t};

/// What applies to chats of one kind: a message notifies, or only mentions and keywords do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Mode {
    pub plain: bool,
    pub encrypted: bool,
}

/// None: the server doesn't have that rule (or has it in a way that can't be shown).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rules {
    pub groups: Option<Mode>,
    pub direct: Option<Mode>,
    pub mentions: Option<bool>,
    pub invites: Option<bool>,
}

fn room_rules(dm: bool) -> (PredefinedUnderrideRuleId, PredefinedUnderrideRuleId, &'static str) {
    if dm {
        (PredefinedUnderrideRuleId::RoomOneToOne, PredefinedUnderrideRuleId::EncryptedRoomOneToOne, ".org.matrix.msc3930.rule.poll_start_one_to_one")
    } else {
        (PredefinedUnderrideRuleId::Message, PredefinedUnderrideRuleId::Encrypted, ".org.matrix.msc3930.rule.poll_start")
    }
}

fn mode(set: &Ruleset, dm: bool) -> Option<Mode> {
    let notifies = |id: &str| set.get(RuleKind::Underride, id).map(|r| r.enabled() && r.triggers_notification());
    let (plain, encrypted, _) = room_rules(dm);
    Some(Mode { plain: notifies(plain.as_str())?, encrypted: notifies(encrypted.as_str())? })
}

fn rules(set: &Ruleset) -> Rules {
    let on = |id: PredefinedOverrideRuleId| set.get(RuleKind::Override, id.as_str()).map(|r| r.enabled());
    Rules { groups: mode(set, false), direct: mode(set, true), mentions: on(PredefinedOverrideRuleId::IsUserMention), invites: on(PredefinedOverrideRuleId::InviteForMe) }
}

async fn fetch(client: &Client) -> Result<Ruleset, String> {
    client.send(get_pushrules_all::v3::Request::new()).with_request_config(patience()).await.map(|r| r.global).map_err(why)
}

pub async fn read(client: &Client) -> Result<Rules, String> {
    fetch(client).await.map(|s| rules(&s))
}

#[derive(Debug, PartialEq)]
enum Step {
    Actions(String, bool),
    Enable(RuleKind, String, bool),
}

/// Only what isn't so yet. None: the rule isn't there.
fn mode_steps(set: &Ruleset, dm: bool, all: bool) -> Option<Vec<Step>> {
    mode(set, dm)?;
    let (plain, encrypted, poll) = room_rules(dm);
    let mut steps = Vec::new();
    for id in [plain.as_str(), encrypted.as_str(), poll] {
        // Not every server has the one for polls.
        let Some(r) = set.get(RuleKind::Underride, id) else { continue };
        if (r.enabled() && r.triggers_notification()) == all {
            continue;
        }
        steps.push(Step::Actions(id.to_string(), all));
        if !r.enabled() {
            steps.push(Step::Enable(RuleKind::Underride, id.to_string(), true));
        }
    }
    Some(steps)
}

fn switch_steps(set: &Ruleset, id: &PredefinedOverrideRuleId, on: bool) -> Option<Vec<Step>> {
    set.get(RuleKind::Override, id.as_str())?;
    let mut ids = vec![(RuleKind::Override, id.as_str().to_string())];
    if *id == PredefinedOverrideRuleId::IsUserMention {
        // The older rules for the same, where a server still has them.
        #[allow(deprecated)]
        ids.extend([
            (RuleKind::Override, PredefinedOverrideRuleId::ContainsDisplayName.as_str().to_string()),
            (RuleKind::Content, PredefinedContentRuleId::ContainsUserName.as_str().to_string()),
        ]);
    }
    Some(ids.into_iter().filter(|(k, i)| set.get(k.clone(), i).is_some_and(|r| r.enabled() != on)).map(|(k, i)| Step::Enable(k, i, on)).collect())
}

async fn write(client: &Client, steps: impl FnOnce(&Ruleset) -> Option<Vec<Step>>) -> Result<(), String> {
    let _one = ONE_AT_A_TIME.lock().await;
    let set = fetch(client).await.map_err(|why| f("Nothing was changed, because what your server has now couldn't be read: {reason}", &[("reason", &why)]))?;
    let steps = steps(&set).ok_or_else(|| t("Your server doesn't have this setting").to_string())?;
    for (n, step) in steps.into_iter().enumerate() {
        let done: Result<(), HttpError> = match step {
            Step::Actions(id, all) => {
                let actions = if all { vec![Action::Notify, Action::SetTweak(Tweak::Sound(SoundTweakValue::Default))] } else { vec![] };
                client.send(set_pushrule_actions::v3::Request::new(RuleKind::Underride, id, actions)).with_request_config(patience()).await.map(|_| ())
            }
            Step::Enable(kind, id, on) => client.send(set_pushrule_enabled::v3::Request::new(kind, id, on)).with_request_config(patience()).await.map(|_| ()),
        };
        if let Err(e) = done {
            let said = if n > 0 {
                "Only a part was changed: {reason}"
            } else if e.as_client_api_error().is_some() {
                "Your server didn't take the change: {reason}"
            } else {
                "It isn't known whether your server took the change: {reason}"
            };
            return Err(f(said, &[("reason", &why(e))]));
        }
    }
    Ok(())
}

pub async fn set_mode(client: &Client, dm: bool, all: bool) -> Result<(), String> {
    write(client, |s| mode_steps(s, dm, all)).await
}

pub async fn set_switch(client: &Client, id: PredefinedOverrideRuleId, on: bool) -> Result<(), String> {
    write(client, |s| switch_steps(s, &id, on)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(v: serde_json::Value) -> Ruleset {
        serde_json::from_value(v).unwrap()
    }

    fn rule(id: &str, on: bool, notify: bool) -> serde_json::Value {
        serde_json::json!({"rule_id": id, "default": true, "enabled": on, "conditions": [], "actions": if notify { vec!["notify"] } else { vec![] }})
    }

    #[test]
    fn shows_what_the_server_has_and_nothing_else() {
        let s = set(serde_json::json!({"underride": [rule(".m.rule.message", true, true), rule(".m.rule.encrypted", true, false), rule(".m.rule.room_one_to_one", true, true)],
            "override": [rule(".m.rule.invite_for_me", false, true)]}));
        let r = rules(&s);
        assert_eq!(r.groups, Some(Mode { plain: true, encrypted: false }));
        // The one for encrypted chats is missing: not known, no default.
        assert_eq!((r.direct, r.mentions, r.invites), (None, None, Some(false)));
        assert_eq!(mode_steps(&s, true, true), None);
        assert_eq!(switch_steps(&s, &PredefinedOverrideRuleId::IsUserMention, true), None);
        assert_eq!(rules(&set(serde_json::json!({}))), Rules { groups: None, direct: None, mentions: None, invites: None });
    }

    #[test]
    fn writes_only_what_differs() {
        let s = set(serde_json::json!({"underride": [rule(".m.rule.message", true, true), rule(".m.rule.encrypted", false, true)]}));
        assert_eq!(mode_steps(&s, false, true).unwrap(), [Step::Actions(".m.rule.encrypted".into(), true), Step::Enable(RuleKind::Underride, ".m.rule.encrypted".into(), true)]);
        assert_eq!(mode_steps(&s, false, false).unwrap(), [Step::Actions(".m.rule.message".into(), false)]);
    }
}
