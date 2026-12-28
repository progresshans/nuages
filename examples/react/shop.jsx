import React, { useCallback, useContext, useEffect, useRef, useState } from "react";
import { Language } from "./shop-language.js";
import { connectOrderRequests, connectShop } from "./shop-api.js";
import { estimate, lineIssue, money, orderIntent, positive, stepQuantity } from "./checkout.js";
import { InvalidInput, OutcomeUnknown, Problem, SessionChanged } from "./wire.js";
import { useRequest, useSessionWatch } from "./react-client.js";
import { Cloud, DeskArt, ProductArt } from "./shop-art.jsx";
import "./style.css";
import "./shop.css";

const copy = { ko: ko => ko, en: (_, en) => en };
const useText = () => copy[useContext(Language)];
const signedOut = error => error instanceof SessionChanged || error?.status === 401 || error?.code === "csrf_failed";
const uncertain = error => error instanceof OutcomeUnknown || error?.code === "commit_unknown" || error?.status >= 500;

function Amount({ minor, currency }) {
  const lang = useContext(Language);
  return <bdi className="amount">{money(minor, currency, lang)}</bdi>;
}

function Notice({ error, retry, login = false, unknown = false }) {
  const t = useText();
  if (!error) return null;
  const reasons = {
    insufficient_stock: t("재고가 부족합니다. 최신 재고를 확인한 뒤 수량을 조정하세요.", "Insufficient stock. Check the updated inventory and adjust quantities."),
    currency_mismatch: t("같은 통화의 상품만 함께 주문할 수 있습니다.", "Order items in one currency at a time."),
    amount_overflow: t("주문 금액이 너무 큽니다. 수량을 줄이세요.", "The total is too large. Reduce quantities."),
    idempotency_conflict: t("이 요청 번호는 다른 주문에 쓰였습니다. 주문 내역을 먼저 확인하세요.", "This request number is tied to another order. Check your history first."),
  };
  let text = reasons[error.code];
  if (signedOut(error)) text = t("세션이 바뀌었습니다. 다시 연결하세요.", "Your session changed. Reconnect to continue.");
  else if (unknown) text = t("주문 결과를 받지 못했습니다. 같은 요청 번호와 상품으로 다시 확인하세요.",
    "No confirmation arrived. Retry the same order with its original request number.");
  else if (login && error.status === 422) text = t("사용자 이름과 비밀번호를 확인하세요.", "Check your username and password.");
  else if (error.status === 404) text = t("조직 또는 상품을 찾을 수 없습니다. 다른 조직 ID를 확인하세요.", "Organization or item unavailable. Check your organization ID.");
  else if (error.status === 403) text = t("현재 계정으로는 이 작업을 할 수 없습니다.", "Your account cannot perform this action.");
  else if (error instanceof InvalidInput && error.path?.[0] === "org") text = t("조직 ID를 확인하세요.", "Check the organization ID.");
  else if (error instanceof InvalidInput || error.status === 422) text = t("표시된 항목을 수정한 뒤 다시 주문하세요.", "Correct the highlighted items and try again.");
  return <div className="notice" role="alert">
    <div>{text || (error instanceof Problem ? error.message : t("서버 연결과 API 명세를 확인하세요.", "Check the server connection and API document."))}
      {error.request_id && <small>{t("요청 ID", "Request ID")} {error.request_id}</small>}
    </div>
    {retry && <button type="button" onClick={retry}>{t("다시 시도", "Retry")}</button>}
  </div>;
}

function SignIn({ org, submit, busy, error }) {
  const t = useText();
  function login(event) {
    event.preventDefault();
    const { username, password, organization } = event.currentTarget.elements;
    submit(username.value, password.value, organization.value);
    password.value = "";
  }
  return <main className="welcome">
    <section className="welcome-sheet">
      <div>
        <small className="eyebrow">Nuages Shop</small>
        <h1>{t("주문 데스크", "Order desk")}</h1>
        <p>{t("우리 조직의 상품을 고르고, 주문과 영수증을 한곳에서 확인하세요.",
          "Choose supplies for your organization and keep your receipts in one place.")}</p>
      </div>
      <DeskArt />
    </section>
    <form className="login" method="post" onSubmit={login}>
      <h2>{t("로그인", "Sign in")}</h2>
      <Notice error={error} login />
      <label>{t("조직 ID", "Organization ID")}
        <input name="organization" inputMode="numeric" defaultValue={org} required />
      </label>
      <label>{t("사용자 이름", "Username")}
        <input name="username" autoComplete="username" autoCapitalize="none" required />
      </label>
      <label>{t("비밀번호", "Password")}
        <input name="password" type="password" autoComplete="current-password" required />
      </label>
      <button className="primary" disabled={busy}>{busy ? t("로그인 중…", "Signing in…") : t("로그인", "Sign in")}</button>
    </form>
  </main>;
}

function usePage(read, org, reset) {
  const lang = useContext(Language);
  const [page, setPage] = useState(1);
  const load = useCallback(() => read(org, { page, lang }), [read, org, page, lang]);
  const result = useRequest(load);
  useEffect(() => {
    if (signedOut(result.error)) reset(result.error);
  }, [result.error, reset]);
  return { ...result, setPage };
}

function Page({ result, children }) {
  const t = useText();
  if (result.loading) return <p className="progress" role="status">{t("불러오는 중…", "Loading…")}</p>;
  if (result.error) return <Notice error={result.error} retry={result.reload} />;
  const { items, page, has_next } = result.data;
  return <>
    {children(items)}
    {(page > 1 || has_next) && <nav aria-label={t("페이지 이동", "Pagination")}>
      <button onClick={() => result.setPage(page - 1)} disabled={page <= 1}>{t("이전", "Previous")}</button>
      <span aria-live="polite">{page}</span>
      <button onClick={() => result.setPage(page + 1)} disabled={!has_next}>{t("다음", "Next")}</button>
    </nav>}
  </>;
}

function Products({ result, add, locked }) {
  const t = useText();
  return <section className="inventory">
    <div className="section-heading">
      <h2>{t("상품 목록", "Products")}</h2>
      <button className="quiet" onClick={result.reload} disabled={result.loading}>
        {t("재고 새로고침", "Refresh stock")}
      </button>
    </div>
    <Page result={result}>{items => items.length ? items.map(item =>
      <article className="product" key={item.id}>
        <ProductArt code={item.code} />
        <div>
          <small>{item.code} · #{item.id}</small>
          <h3>{item.name}</h3>
          {item.category && <small>{item.category.name}</small>}
          <Amount minor={item.price_minor} currency={item.currency} />
        </div>
        <div className="product-action">
          <span className={item.stock === "0" ? "sold" : "available"}>
            {item.stock === "0" ? t("품절", "Sold out") : t("재고 " + item.stock, item.stock + " in stock")}
          </span>
          <button disabled={locked || item.stock === "0"} onClick={() => add(item)}>
            + {t("담기", "Add")}<span className="sr"> {item.name}</span>
          </button>
        </div>
      </article>) : <p className="placeholder">{t("등록된 상품이 없습니다.", "No products are available.")}</p>}
    </Page>
  </section>;
}

function Receipt({ order }) {
  const t = useText();
  return <div className="receipt">
    {order.lines.map(line => <div className="receipt-line" key={line.product_id}>
      <div>
        <strong>{line.name}</strong>
        <small>{line.code} · #{line.product_id}</small>
        <small><Amount minor={line.unit_price_minor} currency={order.currency} /> × {line.quantity}</small>
      </div>
      <Amount minor={line.subtotal_minor} currency={order.currency} />
    </div>)}
    <div className="sum"><strong>{t("주문 합계", "Total")} · {order.currency}</strong>
      <Amount minor={order.total_minor} currency={order.currency} />
    </div>
  </div>;
}

function History({ api, org, reset }) {
  const t = useText();
  const orders = usePage(api.orders, org, reset);
  return <section className="history">
    <div className="section-heading">
      <h2>{t("주문 내역", "Order history")}</h2>
      <button className="quiet" onClick={orders.reload} disabled={orders.loading}>{t("새로고침", "Refresh")}</button>
    </div>
    <Page result={orders}>{items => items.length ? items.map(order =>
      <details key={order.id}>
        <summary>{t("주문", "Order")} #{order.id} · <Amount minor={order.total_minor} currency={order.currency} /></summary>
        <Receipt order={order} />
      </details>) : <p className="placeholder">{t("아직 주문한 상품이 없습니다.", "You have no orders yet.")}</p>}
    </Page>
  </section>;
}

function Approval({ api, org, id, reset, replayed }) {
  const lang = useContext(Language);
  const t = useText();
  const load = useCallback(() => api.progress(org, id, lang), [api, org, id, lang]);
  const { data, loading, error, reload } = useRequest(load);
  useEffect(() => {
    if (signedOut(error)) reset(error);
  }, [error, reset]);
  return <>
    <p className="accepted">{replayed ?
      t("기존 주문을 찾았습니다.", "Retrieved the original order.") :
      t("승인을 요청했습니다.", "Order submitted for approval.")}</p>
    <Notice error={error} />
    <p role="status">
      {loading ? t("승인 상태 확인 중…", "Checking approval…") :
        data && (data.approved ? t("승인 완료", "Approved") : t("승인 대기 중", "Awaiting approval"))}
      {data?.status === 304 && t(" · 변경 없음", " · No change")}
    </p>
    <button type="button" onClick={reload} disabled={loading}>
      {t("승인 상태 새로고침", "Refresh approval status")}
    </button>
  </>;
}

function CartLine({ row, index, issue, change, remove, locked }) {
  const t = useText();
  const { quantity, product } = row;
  const valid = positive(quantity);
  const previous = stepQuantity(quantity, -1);
  const next = stepQuantity(quantity, 1);
  const description = t("수량은 1부터 9223372036854775807까지 앞에 0 없이 입력하세요.", "Use whole digits from 1 to 9223372036854775807 without leading zeros.");
  const message = !valid ? description : issue?.message || (issue && t("이 상품과 수량을 확인하세요.", "Check this item and its quantity."));
  const errorId = "line-error-" + row.key;
  return <li className="cart-line">
    <div className="spread">
      <div><strong>{product.name}</strong><small>{product.code} · #{product.id}</small></div>
      <button type="button" className="quiet remove" disabled={locked} onClick={remove}>
        {t("삭제", "Remove")}<span className="sr"> {product.name} · {index + 1}</span>
      </button>
    </div>
    <div className="spread">
      <div className="stepper">
        <button type="button" disabled={locked || !previous} onClick={() => change(previous)}
          aria-label={product.name + t(" 수량 줄이기", " decrease quantity")}>−</button>
        <input type="text" inputMode="numeric" name={"lines." + index + ".quantity"} value={quantity}
          aria-label={t("수량", "Quantity") + " " + (index + 1) + " · " + product.name}
          aria-invalid={Boolean(message)} aria-describedby={message ? errorId : undefined}
          onChange={event => change(event.target.value)} disabled={locked} />
        <button type="button" disabled={locked || !next}
          onClick={() => change(next)} aria-label={product.name + t(" 수량 늘리기", " increase quantity")}>+</button>
      </div>
      <Amount currency={product.currency} minor={valid ? BigInt(product.price_minor) * BigInt(quantity) : null} />
    </div>
    {message && <p className="row-error" role="alert" id={errorId}>{index + 1} · {message}</p>}
  </li>;
}

function Checkout({ api, user, org, switchOrg, reset, onBusy, onDirty }) {
  const lang = useContext(Language);
  const t = useText();
  const catalog = usePage(api.products, org, reset);
  const [rows, setRows] = useState([]);
  const nextKey = useRef(1);
  const [order, setOrder] = useState(null);
  const [history, setHistory] = useState(false);
  const [organization, setOrganization] = useState(org);
  const pending = useRef(null);
  const quoted = new Map(catalog.data?.items.map(item => [item.id, item]));
  const current = rows.map(row => ({ ...row, product: quoted.get(row.product.id) ?? row.product }));
  const total = estimate(current);
  const receipt = order?.result?.body;
  const waiting = order?.waiting;
  const conflict = order?.error?.code === "idempotency_conflict";
  const frozen = waiting || receipt || order?.unknown || conflict;
  const dirty = !receipt && rows.length > 0;
  const tracking = Boolean(receipt && api.progress);
  const cannotPlace = tracking || waiting || conflict || !rows.length || (!order?.intent && (total.mixed || total.minor == null));

  useEffect(() => {
    onDirty(dirty);
    if (!dirty) return;
    const warn = event => { event.preventDefault(); event.returnValue = true; };
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [dirty, onDirty]);
  const mounted = useRef(true);
  useEffect(() => {
    // Refresh may reconnect effects while a submission is in flight. A
    // genuinely unmounted checkout must not touch a subsequent session.
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);

  function edit(next) {
    if (pending.current) return;
    setRows(next);
    setOrder(null);
  }

  function discard() {
    if (order?.unknown || conflict) return window.confirm(t(
      "이미 접수됐을 수 있습니다. 주문 내역을 확인했나요? 새 주문은 다른 요청 번호를 사용합니다.",
      "The order may have been received. Have you checked your history? A new order will use a different number."));
    return !dirty || window.confirm(t("담은 상품을 모두 지울까요?", "Discard the items in your order?"));
  }

  async function submit(event) {
    event.preventDefault();
    if (pending.current || cannotPlace) return;
    const intent = orderIntent(user.id, org, current, order?.intent);
    pending.current = intent;
    onBusy(true);
    setOrder({ intent, waiting: true, result: order?.result });
    try {
      const result = await api.place(intent, lang);
      if (!mounted.current || pending.current !== intent) return;
      setOrder({ intent, result });
      catalog.reload();
    } catch (error) {
      if (!mounted.current || pending.current !== intent) return;
      if (signedOut(error)) return reset(error);
      setOrder({ intent, error, unknown: !receipt && (order?.unknown || uncertain(error)), result: order?.result });
      if (error.status === 409) catalog.reload();
    } finally {
      if (mounted.current && pending.current === intent) {
        pending.current = null;
        onBusy(false);
      }
    }
  }

  function changeOrg(event) {
    event.preventDefault();
    if (organization !== org && positive(organization) && discard()) switchOrg(organization);
  }

  return <main>
    <div className="workspace">
      <h1>{t("주문 데스크", "Order desk")}</h1>
      <form onSubmit={changeOrg}>
        <label htmlFor="org">{t("조직 ID", "Organization ID")}</label>
        <input id="org" inputMode="numeric" value={organization} aria-invalid={!positive(organization)}
          onChange={e => setOrganization(e.target.value)} disabled={waiting} />
        <button disabled={waiting || organization === org || !positive(organization)}>{t("변경", "Switch")}</button>
        <button type="button" aria-expanded={history} onClick={() => setHistory(!history)}>
          {history ? t("내역 닫기", "Close history") : t("주문 내역", "Order history")}
        </button>
      </form>
    </div>
    {history && <History key={receipt?.id} api={api} org={org} reset={reset} />}
    <div className="checkout">
      <Products result={catalog} locked={Boolean(frozen)}
        add={product => edit([...rows, { key: nextKey.current++, product, quantity: "1" }])} />
      <form id="order" className="order" onSubmit={submit} noValidate>
        <div className="section-heading">
          <h2>{tracking ? t("주문 상태", "Order status") :
            receipt ? t("영수증", "Receipt") : t("담은 상품", "Your order")}</h2>
          <small>{receipt ? "#" + receipt.id : t("조직", "Org") + " #" + org}</small>
        </div>
        <Notice error={order?.error} unknown={order?.unknown} />
        {tracking ? <Approval api={api} org={org} id={receipt.id} reset={reset}
          replayed={order.result.status === 200} /> : receipt ? <>
          <p role="status" className="accepted">{order.result.status === 201 ?
            t("주문이 접수되었습니다.", "Order received.") :
            t("기존 주문의 영수증입니다.", "Retrieved the original receipt.")}</p>
          <Receipt order={receipt} />
        </> : rows.length ? <>
          <ol className="lines">
            {current.map((row, index) => <CartLine key={row.key} row={row} index={index} locked={Boolean(frozen)}
              issue={lineIssue(order?.error, index)} remove={() => edit(rows.filter(item => item.key !== row.key))}
              change={quantity => edit(rows.map(item => item.key === row.key ? { ...item, quantity } : item))} />)}
          </ol>
          {total.mixed ? <p className="row-error" role="alert">
            {t("통화별로 나누어 주문하세요.", "Order each currency separately.")}
          </p> : <div className="sum">
            <strong>{t("예상 합계", "Estimated total")}</strong>
            <Amount currency={total.currency} minor={total.minor} />
          </div>}
          <small>{t("실제 단가와 재고는 주문할 때 확인됩니다.", "Prices and stock are checked when you order.")}</small>
        </> : <p className="placeholder" role="status">
          {t("상품을 담으면 수량과 예상 합계를 확인할 수 있습니다.", "Add a product to choose quantities and review the total.")}
        </p>}
        {order?.intent && <small className="request">{t("주문 요청 번호", "Order request number")}
          <code>{order.intent.body.idempotency_key}</code></small>}
        {(order?.unknown || conflict) && !history &&
          <button type="button" onClick={() => setHistory(true)}>{t("주문 내역 확인", "Check order history")}</button>}
        {!conflict && !tracking && <button type="submit" className={receipt ? "" : "primary"}
          disabled={cannotPlace}>
          {waiting ? t("확인 중…", "Checking…") : receipt ? t("영수증 다시 받기", "Retrieve receipt again") :
            order?.intent ? t("같은 요청 번호로 다시 시도", "Retry the same order") : t("주문하기", "Place order")}
        </button>}
        {(receipt || order?.unknown || conflict) && <button type="button" className={receipt ? "primary" : ""}
          disabled={waiting} onClick={() => { if (discard()) edit([]); }}>
          {t("새 주문", "New order")}
        </button>}
      </form>
    </div>
  </main>;
}

const params = new URLSearchParams(location.search);
const connect = params.get("tracking") === "1" ? connectOrderRequests : connectShop;
const initialLanguage = ["ko", "en"].includes(params.get("lang")) ? params.get("lang") :
  (navigator.language.startsWith("ko") ? "ko" : "en");

export default function Shop() {
  const [lang, setLang] = useState(initialLanguage);
  const t = copy[lang];
  const [org, setOrg] = useState(params.get("org") ?? "1");
  const [session, setSession] = useState(null);
  const [busy, setBusy] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [error, setError] = useState(null);
  const active = useRef(null);
  const api = session?.api;
  const user = session?.user;
  const reset = useCallback(error => {
    api?.invalidate();
    active.current = null;
    setSession(null);
    setError(error);
    setDirty(false);
    setBusy(false);
  }, [api]);
  const notify = useSessionWatch(api, "shop", active, reset, setError);

  async function account(change) {
    if (active.current) return;
    const request = {};
    active.current = request;
    if (change && user) setSession({ api, user: null });
    setBusy(true);
    setError(null);
    try {
      const client = api ?? await connect();
      const user = await (change ? change() : client.session());
      if (active.current !== request) return;
      if (change) notify();
      setSession({ api: client, user });
      setDirty(false);
    } catch (error) {
      if (active.current !== request) return;
      if (!change || signedOut(error) || uncertain(error) || user) reset(error);
      else setError(error);
    } finally {
      if (active.current === request) {
        active.current = null;
        setBusy(false);
        void request.onReturn?.();
      }
    }
  }
  useEffect(() => { if (!api) void account(); }, []);
  useEffect(() => {
    document.documentElement.lang = lang;
    document.title = t("주문 데스크", "Order desk") + " · Nuages Shop";
  }, [lang, t]);

  function login(name, password, organization) {
    if (!positive(organization)) return setError(new Problem(400, {
      title: t("조직 ID는 양의 정수로 입력하세요.", "Enter a positive organization ID."),
    }));
    setOrg(organization);
    void account(() => api.login(name, password));
  }

  function logout() {
    if (!dirty || window.confirm(t("담은 상품과 요청 번호를 지우고 로그아웃할까요?",
      "Sign out and clear the order and its request number?"))) void account(() => api.logout());
  }

  return <Language.Provider value={lang}>
    <header>
      <strong><Cloud />Nuages</strong><span>Shop</span>
      <div className="languages" role="group" aria-label={t("언어", "Language")}>
        {["ko", "en"].map(code => <button key={code} lang={code} aria-pressed={lang === code}
          onClick={() => setLang(code)}>{code === "ko" ? "한국어" : "EN"}</button>)}
      </div>
      {user && <><bdi>{user.username}</bdi>
        <button className="quiet" disabled={busy} onClick={logout}>{t("로그아웃", "Sign out")}</button></>}
    </header>
    {!session ? <main className="connection">{error ?
      <Notice error={error} retry={() => account()} /> :
      <p role="status">{t("Shop에 연결하는 중입니다.", "Connecting to Shop…")}</p>}</main> :
      !user ? <SignIn org={org} busy={busy} error={error} submit={login} /> : <>
        <Notice error={error} />
        <Checkout key={user.id + "/" + org} api={api} user={user} org={org} switchOrg={setOrg}
          reset={reset} onBusy={setBusy} onDirty={setDirty} />
      </>}
  </Language.Provider>;
}
