import React, { useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { connect, InvalidInput, OutcomeUnknown, Problem, SessionChanged } from "./api.js";
import { changes, editable, rebase } from "./draft.js";
import "./style.css";

const korean = navigator.language.startsWith("ko");
const t = (ko, en) => korean ? ko : en;
document.documentElement.lang = t("ko", "en");

function message(error) {
  if (error instanceof SessionChanged) {
    return t("세션이 변경되었습니다. 다시 연결하세요.", "Your session changed. Reconnect to continue.");
  }
  if (error instanceof OutcomeUnknown || error.code === "commit_unknown") {
    return t("처리 결과를 확인하지 못했습니다. 다시 제출하기 전에 최신 상태를 확인하세요.",
      "The result is unknown. Check the current state before submitting again.");
  }
  if (error instanceof InvalidInput) {
    return t("입력값이 게시판의 형식 또는 길이와 맞지 않습니다.", "Check the format and length of your input.");
  }
  return error instanceof Problem ? error.message : t("서버 연결과 API 명세를 확인하세요.", "Check the server and its API document.");
}

function SignIn({ onLogin, busy }) {
  function submit(event) {
    event.preventDefault();
    const { username, password } = event.currentTarget.elements;
    onLogin(username.value, password.value);
    password.value = "";
  }
  return (
    <form className="login" onSubmit={submit} method="post">
      <h1>{t("로그인", "Sign in")}</h1>
      <label>{t("사용자 이름", "Username")}
        <input name="username" autoComplete="username" autoCapitalize="none" required />
      </label>
      <label>{t("비밀번호", "Password")}
        <input name="password" type="password" autoComplete="current-password" required />
      </label>
      <button className="primary" disabled={busy}>{t("로그인", "Sign in")}</button>
    </form>
  );
}

function Conflict({ base, draft, latest, canEdit, replace }) {
  const [choices, setChoices] = useState({});
  const merged = rebase(base, draft, latest, choices);
  return (
    <>
      <small>{t("서버 버전", "Server version")} {latest.version}</small>
      <h3>{latest.title}</h3><p className="body">{latest.content}</p>
      {canEdit && (merged.conflicts.length ? <>
        <p>{t(
          "두 탭에서 같은 항목을 수정했습니다. 항목마다 사용할 값을 선택하세요. 내 수정을 선택하면 다음 저장 때 해당 서버 값이 바뀝니다.",
          "Both tabs edited the same fields. Choose a value for each. Choosing your edit will replace that server value the next time you save."
        )}</p>
        {merged.conflicts.map(field => (
          <fieldset key={field}>
            <legend>{field === "title" ? t("제목", "Title") : t("본문", "Content")}</legend>
            {["server", "mine"].map(choice => (
              <label key={choice}>
                <input type="radio" name={`resolve-${field}`} value={choice}
                  checked={choices[field] === choice}
                  onChange={() => setChoices({ ...choices, [field]: choice })} />
                {choice === "server" ? t("서버 값 유지", "Keep server value") : t("내 수정 사용", "Use my edit")}
              </label>
            ))}
          </fieldset>
        ))}
      </> : <p>{t(
        "내가 수정한 항목만 최신 글에 반영합니다. 내용을 확인한 뒤 저장하세요.",
        "Only your edits will be applied to the latest post. Review the result before saving."
      )}</p>)}
      <button type="button" onClick={() => replace(latest)}>{t("수정 취소 후 최신 글 열기", "Discard changes and load latest")}</button>
      {canEdit && <button type="button" disabled={!merged.draft} onClick={() => replace(latest, merged.draft)}>
        {merged.conflicts.length ? t("선택한 내용으로 편집 계속", "Continue with selected values") : t("새 버전에서 내 수정 계속", "Keep editing my draft on the new version")}
      </button>}
    </>
  );
}

function App() {
  const [api, setApi] = useState();
  const [user, setUser] = useState();
  const [page, setPage] = useState();
  const [post, setPost] = useState();
  const [draft, setDraft] = useState();
  const [latest, setLatest] = useState();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState();
  const [saved, setSaved] = useState("");
  const active = useRef(null);
  const channel = useRef(null);

  const dirty = post && Object.keys(changes(post, draft)).length > 0;
  const leave = () => !dirty || window.confirm(t("수정한 내용을 버릴까요?", "Discard your changes?"));

  function clearAccount() {
    setUser(undefined);
    setPage(undefined);
    select(undefined);
    setSaved("");
  }

  async function run(action) {
    // React may batch state updates. Take the lock synchronously, including
    // repeated submit events before the button's disabled state is painted.
    if (active.current) return;
    const attempt = { onReturn: null };
    active.current = attempt;
    setBusy(true);
    setError(undefined);
    setSaved("");
    try {
      await action();
    } catch (err) {
      if (active.current !== attempt) return;
      if (err instanceof SessionChanged || err.code === "csrf_failed" || err.status === 401 ||
          (!page && (err instanceof OutcomeUnknown || err.status >= 500))) {
        clearAccount();
      }
      setError(err);
    } finally {
      if (active.current === attempt) {
        active.current = null;
        setBusy(false);
        // Repeated returns during one action need just one fresh session read.
        void attempt.onReturn?.();
      }
    }
  }

  function select(row, nextDraft = row && { title: row.title, content: row.content }) {
    setPost(row);
    setDraft(nextDraft);
    setLatest(undefined);
  }

  async function browse(client, number) {
    const result = await client.list(number);
    setPage(result);
    select(result.items[0]);
  }

  async function start() {
    api?.invalidate();
    setApi(undefined);
    clearAccount();
    const client = await connect();
    setApi(client);
    const account = await client.session();
    setUser(account);
    if (account) await browse(client, 1);
  }

  useEffect(() => { void run(start); }, []);
  useEffect(() => {
    if (!api) return;
    let disposed = false;
    function changed() {
      api.invalidate();
      active.current = null;
      clearAccount();
      setError(new SessionChanged());
      setBusy(false);
    }
    // Other React tabs send only a notification. Never broadcast credentials
    // or account data. Returning from an HTML tab also checks the cookie.
    const bus = typeof BroadcastChannel === "function" ? new BroadcastChannel("nuages.board.session") : null;
    channel.current = bus;
    if (bus) bus.onmessage = changed;
    async function visible() {
      if (disposed || document.visibilityState !== "visible") return;
      if (active.current) {
        active.current.onReturn = visible;
        return;
      }
      try {
        await api.checkSession();
      } catch (err) {
        // checkSession ignores responses from an earlier login. A current
        // mismatch still invalidates a read or edit started during this check.
        if (disposed) return;
        if (err instanceof SessionChanged || err.status === 401) changed();
        else if (!active.current) setError(err);
      }
    }
    document.addEventListener("visibilitychange", visible);
    return () => {
      disposed = true;
      document.removeEventListener("visibilitychange", visible);
      bus?.close();
      channel.current = null;
    };
  }, [api]);
  useEffect(() => {
    if (!dirty) return;
    const warn = (event) => { event.preventDefault(); event.returnValue = true; };
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [dirty]);

  function login(username, password) {
    run(async () => {
      const account = await api.login(username, password);
      channel.current?.postMessage("changed");
      setUser(account);
      if (account) await browse(api, 1);
    });
  }

  function logout() {
    if (!leave()) return;
    run(async () => {
      clearAccount();
      const account = await api.logout();
      channel.current?.postMessage("changed");
      setUser(account);
      if (account) await browse(api, 1);
    });
  }

  function replace(row, nextDraft) {
    setPage({ ...page, items: page.items.map(item => item.id === row.id ? row : item) });
    select(row, nextDraft);
  }

  async function readLatest() {
    setLatest(null);
    setLatest(await api.detail(post.id));
  }

  function save(event) {
    event.preventDefault();
    if (!dirty || latest !== undefined) return;
    run(async () => {
      try {
        const row = await api.update(post, draft);
        if (row === undefined) {
          // 204 means committed but outside the current read scope. Remove
          // the previously visible copy even if the next GET fails.
          select(undefined);
          setPage({ ...page, items: page.items.filter(item => item.id !== post.id) });
          await browse(api, page.page);
          setSaved(t("저장했습니다. 이 글은 더 이상 보이지 않습니다.", "Saved. This post is no longer visible."));
          return;
        }
        replace(row);
        setSaved(t("저장했습니다.", "Saved."));
      } catch (err) {
        if (err.status === 409 && err.code === "stale_version") {
          // Never retry a write. Even a failed refresh leaves the draft intact.
          await readLatest();
          return;
        }
        if (err instanceof OutcomeUnknown || err.code === "commit_unknown") setLatest(null);
        throw err;
      }
    });
  }

  function update(event) {
    setDraft({ ...draft, [event.target.name]: event.target.value });
    setSaved("");
  }

  return (
    <>
      <header>
        <strong>Nuages</strong><span>Board</span>
        {user && <><bdi>{user.username}</bdi><button onClick={logout} disabled={busy}>{t("로그아웃", "Sign out")}</button></>}
      </header>
      <main>
        <div className="progress" role="status">{busy ? t("불러오는 중…", "Working…") : saved}</div>
        {error && <div className="error" role="alert">
          {message(error)}
          {error.errors?.map(({ path, code, message }, i) => <p key={i}>{path.join(".")} · {message || code}</p>)}
          {(!page || error.code === "csrf_failed" || error.status === 401) &&
            <button onClick={() => leave() && run(start)} disabled={busy}>{t("다시 연결", "Reconnect")}</button>}
        </div>}
        {user === null && <SignIn onLogin={login} busy={busy} />}
        {user && page && <div className="board">
          <section className="index">
            <h1>{t("게시글", "Posts")}</h1>
            {!page.items.length && <p>{t("표시할 글이 없습니다.", "No posts to show.")}</p>}
            {page.items.map(item =>
              <button className="entry" key={item.id} disabled={busy}
                aria-current={item.id === post?.id ? "true" : undefined}
                onClick={() => leave() && run(() => select(item))}>
                <small>{item.published === undefined ? "" : item.published ? t("게시됨", "Published") : t("초안", "Draft")} · {item.author?.username}</small>
                <bdi>{item.title}</bdi>
              </button>
            )}
            {(page.page > 1 || page.hasNext) && <nav>
              <button disabled={busy || page.page <= 1} onClick={() => leave() && run(() => browse(api, page.page - 1))}>{t("이전", "Previous")}</button>
              <span>{page.page}</span>
              <button disabled={busy || !page.hasNext} onClick={() => leave() && run(() => browse(api, page.page + 1))}>{t("다음", "Next")}</button>
            </nav>}
          </section>
          {post && <section className="editor">
            <small>#{post.id} · {t("버전", "Version")} {post.version}</small>
            {editable(post, user) ? <form onSubmit={save} method="post">
              <label>{t("제목", "Title")}
                <input name="title" value={draft.title} onChange={update} disabled={busy} readOnly={latest !== undefined} required={latest === undefined} />
              </label>
              <label>{t("본문", "Content")}
                <textarea rows="10" name="content" value={draft.content} onChange={update} disabled={busy} readOnly={latest !== undefined} required={latest === undefined} />
              </label>
              {latest !== undefined && <div className="conflict">
                <h2 role="alert">{latest ? t("다른 변경 사항이 있습니다", "This post has changed") :
                  t("최신 상태를 확인하세요", "Check the latest version")}</h2>
                {latest
                  ? <Conflict base={post} draft={draft} latest={latest} canEdit={editable(latest, user)} replace={replace} />
                  : <button type="button" onClick={() => run(readLatest)} disabled={busy}>{t("최신 글 확인", "Check latest version")}</button>}
              </div>}
              <button className="primary" disabled={!dirty || busy || latest !== undefined}>{t("변경 사항 저장", "Save changes")}</button>
            </form> : <>
              <h2>{post.title}</h2><p className="body">{post.content}</p>
              <small>{t("이 예제에서는 본인이 작성한 초안만 수정할 수 있습니다.", "In this example you can edit only your own drafts.")}</small>
            </>}
          </section>}
        </div>}
      </main>
    </>
  );
}

createRoot(document.getElementById("root")).render(<App />);
