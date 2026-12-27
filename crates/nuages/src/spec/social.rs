use super::{body, parameter, password_field, session, success};
use crate::{
    Form,
    auth::{Accounts, social::Kind},
};
use serde_json::{Map, Value, json};

#[derive(Copy, Clone)]
pub(crate) enum SocialStep {
    Start,
    Callback,
    Pending,
    Confirm,
    Verify,
    Unlink,
}

#[derive(Copy, Clone)]
pub(crate) enum MethodStep {
    List,
    SetPassword,
    IssueKey,
    Recover,
}

fn actions(signup: bool, email: bool) -> Vec<&'static str> {
    let mut actions = vec!["login", "link", "reauth"];
    if signup {
        actions.extend(["signup", "connect"]);
        if email {
            actions.push("email");
        }
    }
    actions
}

fn ticket() -> Value {
    json!({"type":"string","pattern":"^[0-9a-f]{64}$"})
}

fn current_password() -> Value {
    let mut field = password_field(1);
    field["description"] = "Required when the account has a password. Otherwise reauthenticate with a linked provider first.".into();
    field
}

fn owner_check() -> Value {
    json!({"type":"object","additionalProperties":false,"properties":{"password":current_password()}})
}

fn issued_key() -> Value {
    json!({"type":"string","readOnly":true,"description":"Shown once. Store this recovery key privately."})
}

// Each pending action accepts only its own fields. A custom signup form
// must not broaden the input accepted by login, linking or reauthentication.
fn confirmation(action: &str, admission: Option<&Form>, profile: Option<&Form>) -> Value {
    let mut required = vec!["action", "ticket"];
    let mut properties = Map::new();
    properties.insert("action".into(), json!({"type":"string","const":action}));
    properties.insert("ticket".into(), ticket());
    match action {
        "link" => {
            properties.insert("password".into(), current_password());
        }
        "email" => {
            properties.insert(
                "email".into(),
                json!({"type":"string","format":"email","writeOnly":true,"maxLength":254}),
            );
            required.push("email");
        }
        "signup" => {
            properties.insert("username".into(), json!({"type":"string"}));
            for form in admission.into_iter().chain(profile) {
                form.properties(&mut properties, &mut required);
            }
        }
        _ => {}
    }
    json!({"type":"object","additionalProperties":false,"required":required,"properties":properties})
}

fn request(operation: &mut Value, responses: &mut Value, schema: Value) {
    operation["requestBody"] = body("application/json", schema);
    responses["429"] = json!({"$ref":"#/components/responses/RateLimited"});
}

impl SocialStep {
    pub(super) fn responses(self, uuid_account: bool, signup: bool, email: bool) -> Value {
        match self {
            Self::Start => success(
                "200",
                json!({
                    "type":"object","required":["authorization_url"],"additionalProperties":false,
                    "properties":{"authorization_url":{"type":"string","format":"uri"}}
                }),
            ),
            Self::Callback => json!({"303":{
                "description":"Continue at the fixed local confirmation page. Denials carry only denied=1.",
                "headers":{"Location":{"schema":{"type":"string","format":"uri-reference"}}}
            }}),
            Self::Pending => success(
                "200",
                json!({
                    "type":"object","required":["action","login","ticket"],"additionalProperties":false,
                    "properties":{"action":{"type":"string","enum":actions(signup,email)},
                        "login":{"type":"string"},"ticket":ticket(),
                        "username":{"type":"string"},"email":{"type":"string"}}
                }),
            ),
            Self::Confirm => {
                let mut result = success("200", session(uuid_account));
                result["200"]["description"] = "Sign-in succeeded. Use the new session.".into();
                result["204"] =
                    json!({"description":"Provider connection or reauthentication completed."});
                if signup {
                    let mut created = session(uuid_account);
                    created["required"] = json!(["user", "csrf", "recovery_key"]);
                    created["properties"]["recovery_key"] = issued_key();
                    result["201"] = success("201", created)["201"].take();
                    result["201"]["description"] =
                        "Account created. Use the new session and save the recovery key.".into();
                    if email {
                        result["202"] = json!({"description":"Email verification requested."});
                    }
                }
                result
            }
            Self::Verify => json!({"204":{"description":"Email verification completed."}}),
            Self::Unlink => json!({"204":{"description":"Link removed. Sign in again."}}),
        }
    }

    pub(super) fn describe(
        self,
        kind: Kind,
        accounts: &Accounts,
        operation: &mut Value,
        responses: &mut Value,
    ) {
        operation["security"] = json!([{"session":[]}]);
        let mut add_query = |name, required| {
            if let Some(items) = operation["parameters"].as_array_mut() {
                items.push(parameter(name, "query", required, json!({"type":"string"})));
            }
        };
        let input = match self {
            Self::Callback => {
                for &name in kind.parameters() {
                    add_query(name, name == "state");
                }
                operation["description"] = format!(
                    "{} sends a code or an error with the original state. Signing in or linking requires a separate confirmation.",
                    kind.label()
                ).into();
                return;
            }
            Self::Pending => {
                add_query("denied", false);
                responses["422"] = json!({"$ref":"#/components/responses/Problem"});
                return;
            }
            Self::Start => json!({
                "type":"object","additionalProperties":false,"required":["action"],
                "properties":{"action":{"type":"string","enum":actions(false,false)}}
            }),
            Self::Confirm => {
                let variants = actions(accounts.allows_social_signup(), accounts.email_login())
                    .into_iter()
                    .map(|action| {
                        confirmation(action, accounts.social_form(), accounts.profile_form())
                    })
                    .collect::<Vec<_>>();
                json!({"oneOf":variants})
            }
            Self::Verify => json!({
                "type":"object","additionalProperties":false,"required":["token"],
                "properties":{"token":{"type":"string","writeOnly":true,"minLength":1}}
            }),
            Self::Unlink => owner_check(),
        };
        request(operation, responses, input);
    }
}

impl MethodStep {
    pub(super) fn responses(self) -> Value {
        match self {
            Self::List => success(
                "200",
                json!({
                    "type":"object","additionalProperties":false,
                    "required":["has_password","recent","verified_email","providers","has_recovery_key"],
                    "properties":{
                        "has_password":{"type":"boolean"},"recent":{"type":"boolean"},
                        "has_recovery_key":{"type":"boolean"},"verified_email":{"type":["string","null"]},
                        "providers":{"type":"array","items":{
                            "type":"object","additionalProperties":false,
                            "required":["slug","label","linked","can_unlink"],
                            "properties":{
                                "slug":{"type":"string"},"label":{"type":"string"},
                                "linked":{"type":"boolean"},"can_unlink":{"type":"boolean"}
                            }
                        }}
                    }
                }),
            ),
            Self::SetPassword => {
                json!({"204":{"description":"First password set. Sign in again."}})
            }
            Self::IssueKey => success(
                "200",
                json!({
                    "type":"object","additionalProperties":false,"required":["recovery_key"],
                    "properties":{"recovery_key":issued_key()}
                }),
            ),
            Self::Recover => json!({"204":{"description":"Account recovered. Sign in again."}}),
        }
    }

    pub(super) fn describe(
        self,
        accounts: &Accounts,
        operation: &mut Value,
        responses: &mut Value,
    ) {
        operation["security"] = json!([{"session":[]}]);
        let input = match self {
            Self::List => {
                operation["description"] =
                    "List the signed-in account's available login and recovery methods.".into();
                return;
            }
            Self::IssueKey => owner_check(),
            Self::SetPassword | Self::Recover => {
                let field = password_field(accounts.minimum_password_chars());
                let mut input = json!({
                    "type":"object","additionalProperties":false,"required":["password","password_confirm"],
                    "properties":{"password":field,"password_confirm":field}
                });
                if matches!(self, Self::Recover) {
                    input["required"] = json!(["recovery_key", "password", "password_confirm"]);
                    input["properties"]["recovery_key"] = password_field(1);
                } else {
                    operation["description"] =
                        "Set the first local password after recent provider authentication.".into();
                }
                input
            }
        };
        request(operation, responses, input);
    }
}
#[cfg(test)]
#[test]
fn signup_fields_and_one_time_keys_are_confined_to_their_respective_steps() {
    let form = Form::new().field(crate::Input::text("invite").secret().required());
    let profile = Form::new().field(crate::Input::text("alias").required());
    let signup = confirmation("signup", Some(&form), Some(&profile));
    assert_eq!(signup["properties"]["alias"]["type"], "string");
    assert!(
        signup["required"]
            .as_array()
            .unwrap()
            .contains(&json!("alias"))
    );
    assert_eq!(signup["properties"]["invite"]["writeOnly"], true);
    assert!(
        signup["required"]
            .as_array()
            .unwrap()
            .contains(&json!("invite"))
    );
    for action in ["email", "login", "connect", "link", "reauth"] {
        let step = confirmation(action, Some(&form), Some(&profile));
        assert!(step["properties"].get("alias").is_none());
    }
    let link = confirmation("link", Some(&form), Some(&profile));
    assert!(link["properties"].get("invite").is_none());
    assert_eq!(link["properties"]["password"]["writeOnly"], true);
    assert!(
        !link["required"]
            .as_array()
            .unwrap()
            .contains(&json!("password"))
    );

    let existing = SocialStep::Confirm.responses(true, false, false);
    assert!(existing.get("201").is_none() && existing.get("202").is_none());
    let enabled = SocialStep::Confirm.responses(true, true, true);
    assert!(enabled["202"].get("content").is_none());
    let created = &enabled["201"]["content"]["application/json"]["schema"];
    assert_eq!(
        created["properties"]["user"]["anyOf"][0]["properties"]["id"]["format"],
        "uuid"
    );
    assert!(
        created["required"]
            .as_array()
            .unwrap()
            .contains(&json!("recovery_key"))
    );
    assert!(
        enabled["200"]["content"]["application/json"]["schema"]["properties"]
            .get("recovery_key")
            .is_none()
    );
}
