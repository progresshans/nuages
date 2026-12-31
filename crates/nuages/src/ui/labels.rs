use minijinja::State;

fn english(state: &State<'_, '_>) -> bool {
    state
        .lookup("lang")
        .is_some_and(|v| v.as_str() == Some("en"))
}

fn generic(state: &State<'_, '_>) -> bool {
    state.lookup("generic").is_some_and(|v| v.is_true())
}

/// Only the editorial layout gives built-in meanings to article fields.
/// Generic resources can freely name a field after an action or status.
pub(super) fn field_label(state: &State<'_, '_>, name: &str, label: Option<&str>) -> String {
    let generic = generic(state);
    if !generic && let Some(roles) = state.lookup("editorial") {
        return editorial_label(name, label, english(state), |role| {
            roles
                .get_attr(role)
                .is_ok_and(|wire| wire.as_str() == Some(name))
        });
    }
    label_for(name, label, english(state), generic)
}

// Translate only selected roles. A different field using an old Board name
// has no special meaning, even on the same editorial resource.
pub(super) fn editorial_label(
    name: &str,
    label: Option<&str>,
    english: bool,
    is_role: impl Fn(&str) -> bool,
) -> String {
    for (role, key) in [
        ("heading", "title"),
        ("body", "content"),
        ("byline", "author"),
        ("aside", "review_note"),
        ("status", "status"),
    ] {
        if is_role(role) {
            return label_for(key, label.filter(|v| *v != name), english, false);
        }
    }
    label_for(name, label, english, true)
}

pub(super) fn label_for(name: &str, label: Option<&str>, en: bool, generic: bool) -> String {
    let label = label.filter(|value| !value.is_empty() && *value != name);
    if generic {
        let default = match name {
            "id" | "name" | "username" | "email" | "version" => text(name, en),
            _ => name,
        };
        return label.unwrap_or(default).to_owned();
    }
    if let Some(custom) = label
        && custom != text(name, !en)
    {
        return custom.to_owned();
    }
    text(name, en).to_owned()
}

pub(super) fn translate(state: &State<'_, '_>, key: &str, provider: Option<&str>) -> String {
    let en = english(state);
    if let Some(provider) = provider {
        return text(key, en).replace("{provider}", provider);
    }
    if !generic(state) {
        return text(key, en).to_owned();
    }
    let (ko, english) = match key {
        "posts" | "latest" => ("목록", "Records"),
        "admin" => ("항목 관리", "Manage records"),
        "new" | "add" => ("항목 추가", "Add record"),
        "edit" | "change" => ("수정", "Edit"),
        "delete" => ("항목 삭제", "Delete record"),
        "delete_warning" => (
            "삭제한 항목은 복구할 수 없습니다.",
            "This permanently deletes the record.",
        ),
        "save_draft" => ("저장", "Save"),
        "back" => ("목록으로", "Back to list"),
        "empty_title" => ("아직 항목이 없습니다", "No records yet"),
        "empty_start" => ("첫 항목을 추가해 보세요.", "Add the first record."),
        "cover" => ("첨부 이미지", "Attached image"),
        "attach" => ("이미지 첨부", "Attach image"),
        "replace" => ("이미지 교체", "Replace image"),
        "remove_confirm" => ("이미지 삭제 확인", "Confirm image removal"),
        "separate_save" => (
            "이미지를 변경하기 전에 수정 내용을 저장하세요.",
            "Save your changes before updating the image.",
        ),
        "reload" => ("최신 항목 보기", "View latest record"),
        "no_results" => ("조건에 맞는 항목이 없습니다", "No matching records"),
        "stale_version" => (
            "항목이 변경되었습니다. 최신 내용을 확인하세요.",
            "The record has changed. Check the latest version.",
        ),
        _ => return text(key, en).to_owned(),
    };
    if en {
        english.to_owned()
    } else {
        ko.to_owned()
    }
}

fn text(key: &str, english: bool) -> &str {
    let (ko, en) = match key {
        "skip" => ("본문 바로가기", "Skip to content"),
        "navigation" => ("주 메뉴", "Main navigation"),
        "posts" => ("게시글", "Posts"),
        "latest" => ("최근 게시글", "Latest posts"),
        "admin" => ("글 관리", "Manage posts"),
        "admin_home" => ("관리 홈", "Administration"),
        "staff_rights" => ("직원별 권한", "Staff permissions"),
        "my_model_grants" => ("내 기본 권한", "My model permissions"),
        "staff_account" => ("직원 사용자 이름", "Staff username"),
        "staff_rights_help" => (
            "계정을 검색하고 모델별로 저장하세요. 쓰기에는 조회 권한도 필요합니다. 그룹 권한은 유지됩니다. 변경한 직원은 다시 로그인해야 합니다.",
            "Find an account and save one model at a time. Include View for writes. Group grants are unchanged. The affected user must sign in again.",
        ),
        "staff_usage_help" => (
            "체크 상자는 모델에 저장할 개인 권한입니다. 현재 기본 작업에는 그룹 권한과 각 관리 화면의 제한이 반영됩니다. 개별 항목과 맞춤 작업은 실행할 때 권한을 다시 확인합니다.",
            "Checkboxes set direct model permissions. Available actions include group grants and account for each editor’s limits. Individual records and custom actions have their own checks.",
        ),
        "staff_available" => ("현재 기본 작업", "Available actions"),
        "staff_none" => ("없음", "None"),
        "staff_needs_view" => ("추가로 필요한 조회 권한", "Missing view permissions"),
        "grant_view" => ("조회", "View"),
        "grant_add" => ("추가", "Add"),
        "grant_change" => ("수정", "Change"),
        "grant_delete" => ("삭제", "Delete"),
        "via_group" => ("그룹에서 허용", "Granted by group"),
        "admin_empty" => (
            "이 계정에서 관리할 수 있는 항목이 없습니다.",
            "No sections are available for this account.",
        ),
        "my_recent_actions" => ("내 최근 작업", "My recent actions"),
        "changed_fields" => ("변경 항목", "Changed fields"),
        "request_number" => ("요청 ID", "Request ID"),
        "staff_saved" => ("권한을 저장했습니다.", "Permissions saved."),
        "recent_create" => ("추가", "Added"),
        "recent_edit" => ("수정", "Changed"),
        "recent_delete" => ("삭제", "Deleted"),
        "admin_sections" => ("관리 항목", "Sections"),
        "login" => ("로그인", "Sign in"),
        "list_edit" => ("목록 편집", "Edit records"),
        "save_selected" => ("선택한 항목 저장", "Save selected records"),
        "list_edit_help" => (
            "이 페이지에서 저장할 항목을 선택하세요. 선택한 항목은 함께 저장됩니다. 선택하지 않은 항목의 입력은 버려집니다.",
            "Select the records to save on this page. They will be saved together. Edits to unchecked records will be discarded.",
        ),
        "list_edit_failed" => ("저장된 항목이 없습니다.", "No records were saved."),
        "no_list_edits" => (
            "이 페이지에서 편집할 수 있는 항목이 없습니다.",
            "No records on this page can be edited.",
        ),
        "connections" => ("계정 연결", "Connections"),
        "social_logins" => ("연결한 계정으로 로그인", "Sign in with a linked account"),
        "social_start" => (
            "소셜 계정으로 로그인 또는 가입",
            "Sign in or join with a social account",
        ),
        "social_join" => ("{provider}로 계속", "Continue with {provider}"),
        "social_signup" => ("가입 정보 확인", "Finish creating your account"),
        "social_signup_help" => (
            "가입하면 바로 로그인됩니다. 다음 화면에서 일회용 복구 키를 보관하세요.",
            "You’ll be signed in when you join. Save your single-use recovery key on the next page.",
        ),
        "social_create" => ("{provider}로 가입하기", "Create account with {provider}"),
        "social_email_help" => (
            "직접 확인할 수 있는 이메일 주소를 입력하세요. 확인 링크를 보내 드립니다.",
            "Enter an email address you can access. We’ll send you a verification link.",
        ),
        "send_verification" => ("확인 메일 요청", "Send verification email"),
        "social_sent" => (
            "요청을 처리할 수 있으면 확인 메일을 보내 드립니다. 이 브라우저에서 메일의 링크를 열어 주세요.",
            "If we can complete your request, we’ll send a verification email. Open its link in this browser.",
        ),
        "social_verify_help" => (
            "직접 요청한 메일이라면 아래 버튼을 눌러 이메일 주소를 확인하세요.",
            "If you requested this email, verify your address to continue.",
        ),
        "social_authenticate" => (
            "이 사이트에서 사용하던 계정으로 먼저 로그인하세요. 로그인한 뒤 연결할 계정을 확인할 수 있습니다.",
            "Sign in to your existing account on this site. You can review the connection before approving it.",
        ),
        "social_connect_target" => ("연결할 사이트 계정", "Account on this site"),
        "social_signout" => (
            "연결을 변경하면 모든 기기에서 로그아웃되고 기존 복구 키가 만료됩니다.",
            "Changing connections signs you out everywhere and invalidates any existing recovery key.",
        ),
        "social_connection" => ("{provider} 연결", "{provider} connection"),
        "social_login" => ("{provider}로 로그인", "Sign in with {provider}"),
        "social_continue" => ("{provider}에서 계속", "Continue on {provider}"),
        "social_link" => ("{provider} 계정 연결", "Connect a {provider} account"),
        "social_unlink" => ("{provider} 연결 해제", "Disconnect {provider}"),
        "social_check" => (
            "본인의 {provider} 계정인지 확인하세요.",
            "Check that this is your {provider} account.",
        ),
        // Existing GitHub template overrides use these keys directly.
        "github_connection" => ("GitHub 연결", "GitHub connection"),
        "github_login" => ("GitHub로 로그인", "Sign in with GitHub"),
        "github_continue" => ("GitHub에서 계속", "Continue on GitHub"),
        "github_link" => ("GitHub 계정 연결", "Connect a GitHub account"),
        "github_unlink" => ("GitHub 연결 해제", "Disconnect GitHub"),
        "github_check" => (
            "본인의 GitHub 계정인지 확인하세요.",
            "Check that this is your GitHub account.",
        ),
        "social_help" | "github_help" => (
            "연결을 변경하면 모든 기기에서 로그아웃되고 기존 복구 키가 만료됩니다. 이 사이트의 비밀번호로 확인하세요.",
            "Changing connections signs you out everywhere and invalidates any existing recovery key. Confirm with your password for this site.",
        ),
        "methods" => ("로그인 수단", "Sign-in methods"),
        "verified_email" => ("확인된 이메일", "Verified email"),
        "connected" => ("연결됨", "Connected"),
        "disconnected" => ("연결 안 됨", "Not connected"),
        "connect" => ("연결", "Connect"),
        "manage_connection" => ("관리", "Manage"),
        "keep_connection" => (
            "마지막 로그인 수단입니다. 먼저 비밀번호를 등록하거나 다른 계정을 연결하세요.",
            "This is your only sign-in method. Set a password or connect another account first.",
        ),
        "reauth" => ("본인 확인", "Verify identity"),
        "reauth_with" => ("{provider}로 본인 확인", "Verify identity with {provider}"),
        "reauth_help" => (
            "본인 확인 후 5분 안에 이 브라우저에서 로그인 수단을 한 번 변경할 수 있습니다.",
            "Once verified, you can make one change in this browser within five minutes.",
        ),
        "reauth_required" => (
            "로그인 수단을 변경하려면 연결된 계정으로 본인 확인을 해 주세요.",
            "Verify your identity with a connected account before changing your sign-in methods.",
        ),
        "current_password" => ("현재 비밀번호", "Current password"),
        "password_set" => ("비밀번호가 설정되어 있습니다.", "Your password is set."),
        "password_missing" => (
            "아직 비밀번호가 없습니다.",
            "You haven’t set a password yet.",
        ),
        "set_password" => ("비밀번호 설정", "Set password"),
        "set_password_help" => (
            "비밀번호를 설정하면 모든 기기에서 로그아웃되고 기존 복구 키가 만료됩니다. 다시 로그인한 뒤 새 키를 발급하세요.",
            "Setting a password signs you out everywhere and invalidates any existing recovery key. Sign back in to generate a new key.",
        ),
        "recovery_key" => ("복구 키", "Recovery key"),
        "save_key" => ("복구 키를 보관하세요", "Save your recovery key"),
        "save_key_help" => (
            "이 키는 한 번만 표시됩니다. 복구 후 로그인할 때 쓸 아래 계정 정보와 함께 안전한 곳에 보관하세요.",
            "This key appears only once. Store it privately along with the sign-in ID shown below. You’ll need that ID after recovery.",
        ),
        "key_saved" => ("키를 보관했습니다", "I’ve saved my key"),
        "issue_key" => ("복구 키 발급", "Generate recovery key"),
        "replace_key" => ("복구 키 재발급", "Replace recovery key"),
        "issue_key_help" => (
            "로그인할 수 없을 때 일회용 복구 키로 새 비밀번호를 설정할 수 있습니다.",
            "A single-use recovery key lets you set a new password if you can’t sign in.",
        ),
        "replace_key_help" => (
            "복구 키가 이미 있습니다. 새 키를 발급하면 이전 키는 사용할 수 없습니다.",
            "You already have a recovery key. Replacing it will disable the previous key.",
        ),
        "recover" => ("복구 키로 계정 복구", "Use a recovery key"),
        "recover_help" => (
            "일회용 복구 키로 새 비밀번호를 설정하세요. 모든 기기에서 로그아웃되므로 다시 로그인해야 합니다.",
            "Use your single-use recovery key to set a new password. This signs you out on all devices. Sign in again to continue.",
        ),
        "recover_submit" => ("비밀번호 재설정", "Reset password"),
        "logout" => ("로그아웃", "Sign out"),
        "signup" => ("회원가입", "Create account"),
        "new" => ("새 글 쓰기", "Write a post"),
        "edit" => ("글 수정", "Edit post"),
        "add" => ("글 추가", "Add post"),
        "change" => ("글 검토 및 수정", "Review and edit"),
        "delete" => ("글 삭제", "Delete post"),
        "delete_warning" => (
            "삭제하면 이 글을 복구할 수 없습니다.",
            "This permanently deletes the post.",
        ),
        "delete_confirm" => ("영구 삭제", "Delete permanently"),
        "read_only" => ("읽기 전용", "Read only"),
        "save" => ("변경 사항 저장", "Save changes"),
        "save_draft" => ("초안 저장", "Save draft"),
        "draft_hint" => (
            "초안은 작성자와 검토자만 볼 수 있습니다.",
            "Only you and reviewers can read your draft.",
        ),
        "cancel" => ("취소", "Cancel"),
        "back" => ("목록으로", "Back to posts"),
        "search" => ("검색", "Search"),
        "search_title" => ("제목으로 검색", "Search by title"),
        "list_filters" => ("목록 조건", "List filters"),
        "apply_filters" => ("적용", "Apply"),
        "exact_value" => ("정확한 값", "Exact value"),
        "blank_filter" => ("입력란이 비었을 때", "When the input is blank"),
        "blank_filter_help" => (
            "값 없음이나 빈 문자열을 선택하려면 해당 입력란을 비우세요.",
            "Leave the input blank when selecting no value or an empty string.",
        ),
        "sort" => ("정렬", "Sort"),
        "default_order" => ("기본 순서", "Default order"),
        "ascending" => ("오름차순", "Ascending"),
        "descending" => ("내림차순", "Descending"),
        "sort_ascending" => ("오름차순 정렬", "Sort ascending"),
        "sort_descending" => ("내림차순 정렬", "Sort descending"),
        "clear" => ("검색 조건 초기화", "Clear search"),
        "yes" => ("예", "Yes"),
        "no" => ("아니요", "No"),
        "all_values" => ("전체", "All"),
        "empty_value" => ("값 없음", "No value"),
        "actions" => ("작업", "Actions"),
        "factor" => (
            "직원용 인증 코드 또는 복구 코드",
            "Staff authenticator or recovery code",
        ),
        "history" => ("변경 이력", "History"),
        "no_history" => ("표시할 변경 이력이 없습니다.", "No visible changes."),
        "operator" => ("처리자", "Actor"),
        "view" => ("보기", "View"),
        "all" => ("모든 상태", "All statuses"),
        "status" => ("게시 상태", "Status"),
        "draft" => ("초안", "Draft"),
        "drafts" => ("초안", "Drafts"),
        "published" => ("게시됨", "Published"),
        "publish" => ("게시 승인", "Publish"),
        "publish_selected" => ("선택한 초안 게시", "Publish selected"),
        "run" => ("실행", "Run"),
        "run_selected" => ("선택 항목 실행", "Run on selected records"),
        "all_matching" => ("검색 결과 전체", "All matching records"),
        "confirm_action" => ("작업 확인", "Confirm action"),
        "selected" => ("선택한 항목", "Selected records"),
        "select_records" => (
            "작업할 항목을 선택하세요.",
            "Select records for this action.",
        ),
        "action_results" => ("작업 결과", "Action results"),
        "more_inline" => (
            "나머지 항목은 전체 관리 목록에서 확인하세요.",
            "Open the full list to view more records.",
        ),
        "rolled_back" => (
            "함께 선택한 항목에서 오류가 발생해 저장하지 않았습니다.",
            "Not saved because another selection failed.",
        ),
        "atomic" => ("일괄 적용", "All or none"),
        "completed" => ("처리 완료", "Completed"),
        "select" => ("선택", "Select"),
        "select_drafts" => ("게시할 초안을 선택하세요.", "Select drafts to publish."),
        "publishing_results" => ("게시 처리 결과", "Publishing results"),
        "version" => ("버전", "Version"),
        "empty_title" => ("아직 게시글이 없습니다", "No posts yet"),
        "empty_start" => (
            "첫 글을 초안으로 저장해 보세요.",
            "Start by saving your first draft.",
        ),
        "login_write" => ("로그인하고 글 쓰기", "Sign in to write"),
        "empty_login" => (
            "로그인하면 첫 글을 쓸 수 있습니다.",
            "Sign in to write the first post.",
        ),
        "no_results" => ("조건에 맞는 글이 없습니다", "No matching posts"),
        "page" => ("페이지", "Page"),
        "prev" => ("이전", "Previous"),
        "next" => ("다음", "Next"),
        "title" => ("제목", "Title"),
        "name" => ("이름", "Name"),
        "id" => ("ID", "ID"),
        "content" => ("본문", "Content"),
        "author" => ("작성자", "Author"),
        "review_note" => ("검토 메모", "Review note"),
        "attachments" => ("첨부파일", "Attachments"),
        "files_save" => ("첨부파일 저장", "Save attachments"),
        "files_replace" => (
            "파일을 선택한 항목만 교체합니다. 그 항목의 기존 파일은 모두 삭제됩니다.",
            "Selecting files replaces all existing files in that field. Empty fields are unchanged.",
        ),
        "files_count" => ("최대 파일 수", "Maximum files"),
        "files_size" => ("파일당 최대", "Per-file limit"),
        "files_confirm" => ("파일 삭제 확인", "Confirm file removal"),
        "files_remove" => ("파일 삭제", "Remove file"),
        "cover" => ("대표 이미지", "Cover image"),
        "attach" => ("대표 이미지 추가", "Add cover image"),
        "replace" => ("대표 이미지 교체", "Replace cover image"),
        "file" => ("이미지 선택", "Choose an image"),
        "file_hint" => (
            "JPEG 또는 PNG 한 장을 선택하세요.",
            "Choose one JPEG or PNG image.",
        ),
        "separate_save" => (
            "글 수정 내용은 먼저 저장하세요.",
            "Save text changes before updating the image.",
        ),
        "upload" => ("이미지 저장", "Save image"),
        "remove" => ("이미지 삭제", "Remove image"),
        "remove_confirm" => ("대표 이미지 삭제 확인", "Confirm removal"),
        "username" => ("사용자 이름", "Username"),
        "display_name" => ("공개 사용자 이름", "Public username"),
        "email_change" => ("이메일 변경", "Change email"),
        "email_confirm" => ("이메일 확인", "Verify email"),
        "email_sent" => ("이메일을 확인하세요", "Check your email"),
        "email_signup_help" => (
            "이메일로 로그인합니다. 공개 사용자 이름에는 @를 사용할 수 없습니다.",
            "Use your email to sign in. Choose a public username without @.",
        ),
        "bound_address_help" => (
            "새 주소로 보낸 확인 링크를 이 브라우저에서 열어 주세요. 승인 전까지 기존 주소로 로그인할 수 있습니다.",
            "Open the verification link for the new address in this browser. Your current address stays active until you confirm.",
        ),
        "bound_address_confirm" => (
            "직접 요청한 주소 변경인지 확인하세요. 승인하면 모든 기기에서 로그아웃되고 이전 복구 키가 만료됩니다.",
            "Confirm only if you requested this change. You’ll be signed out everywhere and any previous recovery key will expire.",
        ),
        "email_change_help" => (
            "새 주소와 현재 비밀번호를 입력하세요. 이메일을 확인하면 모든 기기에서 로그아웃됩니다.",
            "Enter your new email and current password. Confirming the change signs you out on all devices.",
        ),
        "email_confirm_help" => (
            "직접 요청했다면 가입할 때 정한 비밀번호 또는 현재 비밀번호를 입력하세요.",
            "If you requested this link, enter the password you chose at signup or your current password.",
        ),
        "email_sent_help" => (
            "요청을 처리할 수 있으면 입력한 주소로 확인 링크를 보냅니다. 만료된 경우 다시 요청하세요.",
            "If the request can be completed, a verification link will be sent to the address you entered. Request another link if it expires.",
        ),
        "password" => ("비밀번호", "Password"),
        "password_confirm" => ("비밀번호 확인", "Confirm password"),
        "new_password" => ("새 비밀번호", "New password"),
        "email" => ("이메일", "Email"),
        "reset" => ("비밀번호 찾기", "Forgot password"),
        "confirm" => ("새 비밀번호 설정", "Set a new password"),
        "send_reset" => ("재설정 링크 요청", "Request a reset link"),
        "reset_help" => (
            "등록된 복구 주소가 있으면 비밀번호 재설정 링크를 보내 드립니다.",
            "If a recovery address is on file, we’ll send a link to reset your password.",
        ),
        "confirm_help" => (
            "비밀번호를 바꾸면 모든 기기에서 로그아웃됩니다.",
            "Changing your password signs you out on all devices.",
        ),
        "forgot" => ("비밀번호를 잊으셨나요?", "Forgot your password?"),
        "have_account" => ("이미 계정이 있나요?", "Already have an account?"),
        "need_account" => ("처음 방문하셨나요?", "New here?"),
        "back_login" => ("로그인으로 돌아가기", "Back to sign in"),
        "optional" => ("선택 사항", "Optional"),
        "inline_errors" => (
            "함께 저장할 항목을 확인하세요.",
            "Check the related records below.",
        ),
        "inline_row" => ("행", "Row"),
        "inline_new" => ("새 항목", "New"),
        "inline_hint" => (
            "필요한 행만 작성하세요. 비워 둔 새 행은 추가되지 않습니다.",
            "Fill in only the rows you need. Blank new rows are skipped.",
        ),
        "undecided" => ("미결정", "Not set"),
        "choose_again" => ("다시 선택하세요", "Choose again"),
        "choice_unavailable" => (
            "선택한 항목을 사용할 수 없습니다. 현재 목록에서 다시 선택하세요.",
            "This choice is unavailable. Choose again from the current list.",
        ),
        "choose_option" => ("항목을 선택하세요", "Select an option"),
        "find_option" => ("선택할 항목 검색", "Find an option"),
        "no_choices" => ("선택할 항목이 없습니다.", "No options available."),
        "option_page" => ("선택 목록 페이지", "Options page"),
        "keep_current" => ("기존 값 유지", "Keep current value"),
        "keep_if_blank" => (
            "비워 두면 기존 값을 유지합니다.",
            "Leave blank to keep the current value.",
        ),
        "when_blank" => ("비워 둘 때 저장할 값", "When left blank, save"),
        "empty_string" => ("빈 문자열", "Empty string"),
        "blank_help" => (
            "내용을 입력하면 이 선택과 관계없이 그대로 저장합니다.",
            "Any text you enter is saved as written, regardless of this choice.",
        ),
        "error" => (
            "요청을 처리하지 못했습니다",
            "We couldn’t complete your request",
        ),
        "request_id" => ("요청 ID", "Request ID"),
        "validation_failed" => ("입력 내용을 확인하세요.", "Check the following fields."),
        "required" | "blank" => ("필수 항목입니다.", "This field is required."),
        "too_long" => (
            "입력할 수 있는 길이를 초과했습니다.",
            "This entry is too long.",
        ),
        "raw_too_long" => (
            "공백을 포함한 원래 입력이 너무 깁니다.",
            "The original entry, including spaces, is too long.",
        ),
        "too_few_rows" => ("작성한 행이 부족합니다.", "Add more rows."),
        "too_many_rows" => ("작성한 행이 너무 많습니다.", "Remove one or more rows."),
        "too_small" => ("최솟값보다 작습니다.", "This value is below the minimum."),
        "invalid_type" | "invalid_value" => ("올바른 값을 입력하세요.", "Enter a valid value."),
        "invalid_url" => (
            "호스트가 있는 HTTP 또는 HTTPS 주소를 입력하세요.",
            "Enter an HTTP or HTTPS URL with a host.",
        ),
        "unknown_field" => ("허용되지 않은 항목입니다.", "This field is not accepted."),
        "invalid_version" => (
            "최신 버전을 확인하고 다시 시도하세요.",
            "Check the latest version and try again.",
        ),
        "empty_change" => ("변경할 내용을 입력하세요.", "Enter a change to save."),
        "invalid_image" => (
            "읽을 수 있는 JPEG 또는 PNG 파일을 선택하세요.",
            "Choose a valid JPEG or PNG image.",
        ),
        "image_limit" => (
            "더 작은 크기의 이미지를 선택하세요.",
            "Choose an image with smaller dimensions.",
        ),
        "image_output_limit" => (
            "이미지 변환 후 용량이 제한을 초과했습니다.",
            "The converted image exceeds the size limit.",
        ),
        "invalid_request" => ("요청 형식을 확인하세요.", "Check the request format."),
        "login_required" => ("로그인이 필요합니다.", "Sign in to continue."),
        "forbidden" => (
            "이 작업을 할 권한이 없습니다.",
            "You don’t have permission to do that.",
        ),
        "csrf_failed" => (
            "페이지를 새로 열고 다시 시도하세요.",
            "Open the page again and retry.",
        ),
        "not_found" => ("페이지를 찾을 수 없습니다.", "Page not found."),
        "method_not_allowed" => (
            "지원하지 않는 요청 방식입니다.",
            "That request method is not supported.",
        ),
        "request_timeout" => ("요청 시간이 초과되었습니다.", "The request timed out."),
        "constraint" => (
            "연결된 데이터와 충돌합니다.",
            "This change conflicts with related data.",
        ),
        "duplicate" => ("이미 사용 중인 값입니다.", "This value is already in use."),
        "duplicate_profile" => (
            "이미 사용 중인 프로필 값이 있습니다. 다른 값을 입력하세요.",
            "A profile value is already in use. Choose a different value.",
        ),
        "stale_version" => (
            "글이 변경되었습니다. 최신 내용을 확인하세요.",
            "The post has changed. Check the latest version.",
        ),
        "reload" => ("최신 내용 보기", "View latest version"),
        "body_limit" => (
            "요청 크기가 제한을 초과했습니다.",
            "The request exceeds the size limit.",
        ),
        "unsupported_media" => ("지원하지 않는 형식입니다.", "This format is not supported."),
        "rate_limited" => (
            "시도 횟수를 초과했습니다. 잠시 후 다시 시도하세요.",
            "Too many attempts. Try again later.",
        ),
        "internal" => (
            "요청 처리 중 문제가 발생했습니다.",
            "Something went wrong while processing the request.",
        ),
        "commit_unknown" => (
            "저장 여부를 확인한 후 다시 시도하세요.",
            "Check whether the change was saved before trying again.",
        ),
        "unavailable" => (
            "일시적으로 사용할 수 없습니다. 잠시 후 다시 시도하세요.",
            "Temporarily unavailable. Try again later.",
        ),
        _ => return crate::auth::message(key, !english).unwrap_or(key),
    };
    if english { en } else { ko }
}

#[cfg(feature = "i18n")]
pub(super) fn install(env: &mut minijinja::Environment<'static>, catalog: crate::i18n::Catalog) {
    let messages = catalog.clone();
    env.add_function(
        "t",
        move |state: &State<'_, '_>, key: &str, provider: Option<&str>| {
            let locale = messages.current(state);
            // Generic records use the same verb on creation and update unless
            // a translation explicitly distinguishes saving a draft.
            let fallback = (key == "save_draft" && generic(state)).then_some("save");
            let custom = locale.lookup_or(key, fallback);
            match (custom, provider) {
                (Some(text), Some(name)) => text.replace("{provider}", name),
                (Some(text), None) => text.to_owned(),
                (None, _) => translate(state, key, provider),
            }
        },
    );
    let titles = catalog.clone();
    env.add_function(
        "label_or",
        move |state: &State<'_, '_>, key: &str, fallback: &str| {
            titles
                .current(state)
                .lookup(key)
                .unwrap_or(fallback)
                .to_owned()
        },
    );
    use crate::i18n::Key;
    let fields = catalog.clone();
    env.add_function(
        "field_label",
        move |state: &State<'_, '_>, name: &str, label: Option<&str>| {
            localized(&fields, state, |scope| Key::scoped("field", scope, name))
                .map(str::to_owned)
                .unwrap_or_else(|| field_label(state, name, label))
        },
    );
    let help = catalog.clone();
    env.add_function(
        "field_help",
        move |state: &State<'_, '_>, name: &str, fallback: &str| {
            localized(&help, state, |scope| Key::scoped("help", scope, name))
                .unwrap_or(fallback)
                .to_owned()
        },
    );
    let choices = catalog.clone();
    env.add_function(
        "choice_label",
        move |state: &State<'_, '_>, name: &str, value: &str, fallback: &str| {
            localized(&choices, state, |scope| Key::choice(scope, name, value))
                .unwrap_or(fallback)
                .to_owned()
        },
    );
    env.add_function(
        "error_message",
        move |state: &State<'_, '_>, code: &str, field: Option<&str>, child: Option<&str>| {
            localized(&catalog, state, |scope| {
                Key::error(child.or(scope), field, code)
            })
            .map(str::to_owned)
        },
    );
}

#[cfg(feature = "i18n")]
fn localized<'a>(
    catalog: &'a crate::i18n::Catalog,
    state: &State<'_, '_>,
    key: impl FnOnce(Option<&str>) -> crate::i18n::Key,
) -> Option<&'a str> {
    let scope = state
        .lookup("translation_scope")
        .or_else(|| state.lookup("resource_name"));
    catalog
        .current(state)
        .translated(&key(scope.as_ref().and_then(|value| value.as_str())))
}
