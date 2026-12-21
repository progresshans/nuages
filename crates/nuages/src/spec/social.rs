use super::{body, parameter, password_field, session, success};
use crate::auth::{Accounts, social::Kind};
use serde_json::{Value, json};

#[derive(Copy, Clone)]
pub(crate) enum SocialStep {
    Start,
    Callback,
    Pending,
    Confirm,
    Unlink,
}

#[derive(Copy, Clone)]
pub(crate) enum MethodStep {
    List,
    SetPassword,
    IssueKey,
    Recover,
}

const ACTIONS: [&str; 3] = ["login", "link", "reauth"];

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

fn confirmation(action: &str) -> Value {
    let mut input = json!({"type":"object","additionalProperties":false,"required":["action","ticket"],
        "properties":{"action":{"type":"string","const":action},"ticket":ticket()}});
    if action == "link" {
        input["properties"]["password"] = current_password();
    }
    input
}

fn request(operation: &mut Value, responses: &mut Value, schema: Value) {
    operation["requestBody"] = body("application/json", schema);
    responses["429"] = json!({"$ref":"#/components/responses/RateLimited"});
}

impl SocialStep {
    pub(super) fn responses(self, uuid_account: bool) -> Value {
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
                    "properties":{"action":{"type":"string","enum":ACTIONS},
                        "login":{"type":"string"},"ticket":ticket()}
                }),
            ),
            Self::Confirm => {
                let mut result = success("200", session(uuid_account));
                result["200"]["description"] = "Sign-in succeeded. Use the new session.".into();
                result["204"] =
                    json!({"description":"Provider connection or reauthentication completed."});
                result
            }
            Self::Unlink => json!({"204":{"description":"Link removed. Sign in again."}}),
        }
    }

    pub(super) fn describe(self, kind: Kind, operation: &mut Value, responses: &mut Value) {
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
                "properties":{"action":{"type":"string","enum":ACTIONS}}
            }),
            Self::Confirm => {
                json!({"oneOf":ACTIONS.map(confirmation)})
            }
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
