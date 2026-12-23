//! Derivation of command words and flag names from Trello paths and parameters.

use std::collections::BTreeMap;

use trello_wrapper::inventory::Method;

/// Convert a Trello name to kebab-case: `idList` -> `id-list`,
/// `memberCreator_fields` -> `member-creator-fields`,
/// `prefs/permissionLevel` -> `prefs-permission-level`, `callbackURL` -> `callback-url`.
pub fn kebab(name: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    for part in name
        .split(['_', '/', '-', '$'])
        .filter(|part| !part.is_empty())
    {
        let chars: Vec<char> = part.chars().collect();
        let mut word = String::new();
        for (i, &c) in chars.iter().enumerate() {
            let boundary = i > 0
                && c.is_ascii_uppercase()
                && (chars[i - 1].is_ascii_lowercase()
                    || chars[i - 1].is_ascii_digit()
                    || chars
                        .get(i + 1)
                        .is_some_and(|next| next.is_ascii_lowercase())
                        && chars[i - 1].is_ascii_uppercase());
            if boundary && !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
            word.push(c.to_ascii_lowercase());
        }
        if !word.is_empty() {
            words.push(word);
        }
    }
    words.join("-")
}

/// What the generator knows about a route's success response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseShape {
    Array,
    Object,
    Unknown,
}

/// Derive the command for a route.
///
/// - The first segment names the group (`groups` renames it).
/// - Each later literal segment adds a word; a parameter that directly follows
///   another parameter (such as `{field}` in `/boards/{id}/{field}`) adds its name.
/// - A final literal listed in `action_segments` becomes the verb.
/// - Otherwise the verb follows the method: `get`/`list`, `create`, `update`, `delete`.
pub fn derive_command(
    method: Method,
    path: &str,
    shape: ResponseShape,
    groups: &BTreeMap<String, String>,
    action_segments: &[String],
) -> String {
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let Some((first, rest)) = segments.split_first() else {
        return String::new();
    };
    let mut words = vec![groups.get(*first).cloned().unwrap_or_else(|| kebab(first))];
    let mut previous_was_param = false;
    for segment in rest {
        match param_name(segment) {
            Some(name) => {
                if previous_was_param {
                    words.push(kebab(name));
                }
                previous_was_param = true;
            }
            None => {
                words.push(kebab(segment));
                previous_was_param = false;
            }
        }
    }
    let ends_with_param = segments.last().is_some_and(|s| param_name(s).is_some());
    let last_literal = segments.last().copied().unwrap_or_default();

    let verb = if !ends_with_param
        && words.len() > 1
        && action_segments.iter().any(|action| action == last_literal)
    {
        words.pop().unwrap_or_default()
    } else {
        match method {
            Method::Get if ends_with_param => "get".to_owned(),
            Method::Get => match shape {
                ResponseShape::Array => "list".to_owned(),
                ResponseShape::Object => "get".to_owned(),
                ResponseShape::Unknown => {
                    let plural = words.len() > 1 && words.last().is_some_and(|w| w.ends_with('s'));
                    if plural { "list" } else { "get" }.to_owned()
                }
            },
            Method::Post => "create".to_owned(),
            Method::Put => "update".to_owned(),
            Method::Delete => "delete".to_owned(),
        }
    };
    words.push(verb);
    words.join(" ")
}

fn param_name(segment: &str) -> Option<&str> {
    segment.strip_prefix('{')?.strip_suffix('}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kebab_handles_trello_names() {
        for (name, expected) in [
            ("idList", "id-list"),
            ("fields", "fields"),
            ("memberCreator_fields", "member-creator-fields"),
            ("prefs/permissionLevel", "prefs-permission-level"),
            ("prefs_permissionLevel", "prefs-permission-level"),
            ("callbackURL", "callback-url"),
            ("boardsInvited_fields", "boards-invited-fields"),
            ("checkItem_fields", "check-item-fields"),
            ("customFields", "custom-fields"),
            ("markAsViewed", "mark-as-viewed"),
            (
                "prefs/boardVisibilityRestrict/org",
                "prefs-board-visibility-restrict-org",
            ),
            ("zIndex", "z-index"),
        ] {
            assert_eq!(kebab(name), expected, "{name}");
        }
    }

    fn derive(method: Method, path: &str, shape: ResponseShape) -> String {
        let groups = BTreeMap::from([("organizations".to_owned(), "workspaces".to_owned())]);
        let actions = vec!["generate".to_owned(), "markAsViewed".to_owned()];
        derive_command(method, path, shape, &groups, &actions)
    }

    #[test]
    fn verbs_follow_method_and_shape() {
        use ResponseShape::*;
        for (method, path, shape, expected) in [
            (Method::Get, "/boards/{id}", Object, "boards get"),
            (Method::Put, "/boards/{id}", Unknown, "boards update"),
            (Method::Delete, "/boards/{id}", Unknown, "boards delete"),
            (Method::Post, "/boards", Unknown, "boards create"),
            (
                Method::Get,
                "/boards/{id}/cards",
                Unknown,
                "boards cards list",
            ),
            (Method::Get, "/cards/{id}/board", Unknown, "cards board get"),
            (
                Method::Get,
                "/cards/{id}/actions",
                Array,
                "cards actions list",
            ),
            (
                Method::Get,
                "/boards/{id}/{field}",
                Unknown,
                "boards field get",
            ),
            (Method::Get, "/organizations/{id}", Object, "workspaces get"),
            (Method::Get, "/emoji", Unknown, "emoji get"),
        ] {
            assert_eq!(derive(method, path, shape), expected, "{method} {path}");
        }
    }

    #[test]
    fn nested_resources_keep_their_words() {
        assert_eq!(
            derive(
                Method::Put,
                "/cards/{idCard}/checklist/{idChecklist}/checkItem/{idCheckItem}",
                ResponseShape::Unknown
            ),
            "cards checklist check-item update"
        );
        assert_eq!(
            derive(
                Method::Put,
                "/members/{id}/notificationChannelSettings/{channel}/{blockedKeys}",
                ResponseShape::Unknown
            ),
            "members notification-channel-settings blocked-keys update"
        );
    }

    #[test]
    fn action_segments_become_the_verb() {
        assert_eq!(
            derive(
                Method::Post,
                "/boards/{id}/calendarKey/generate",
                ResponseShape::Unknown
            ),
            "boards calendar-key generate"
        );
        assert_eq!(
            derive(
                Method::Post,
                "/boards/{id}/markAsViewed",
                ResponseShape::Unknown
            ),
            "boards mark-as-viewed"
        );
    }
}
