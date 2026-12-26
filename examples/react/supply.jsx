import React, { useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { connectSupply } from "./supply-api.js";
import { operations } from "./supply.generated.js";
import "./style.css";
import "./supply.css";

function Catalog({ client, mode }) {
  const searchable = Object.hasOwn(operations[mode].query, "q");
  const [query, setQuery] = useState({ page: 1 });
  const [result, setResult] = useState(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let active = true;
    setFailed(false);
    setResult(null);
    client[mode](query).then(
      data => { if (active) setResult(data); },
      () => { if (active) setFailed(true); },
    );
    return () => { active = false; };
  }, [client, mode, query]);

  function search(event) {
    event.preventDefault();
    const q = new FormData(event.currentTarget).get("q").trim();
    setQuery(q ? { page: 1, q } : { page: 1 });
  }

  return <>
    <p className="catalog-hint">
      {searchable ? "상품명으로 검색하고 공개된 품번을 확인하세요." : "이 버전은 상품 목록에서 이름과 ID만 보여 줍니다."}
    </p>
    {searchable && <form className="catalog-search" onSubmit={search}>
      <input aria-label="상품명" type="search" name="q" placeholder="상품명 검색" />
      <button className="primary" type="submit">검색</button>
    </form>}
    {failed ? <div className="error" role="alert">
      상품을 불러올 수 없습니다. 서버의 API 버전과 응답 형식을 확인하세요.
      <button onClick={() => setQuery({ ...query })}>다시 시도</button>
    </div> : !result ? <p role="status">상품을 불러오는 중입니다.</p> : <>
      <div className="catalog-grid">
        {result.items.map((item, index) => <article key={item.id ?? index}>
          {Object.hasOwn(item, "id") && <small>#{item.id}</small>}
          <h2>{item.name ?? "상품명 비공개"}</h2>
          {Object.hasOwn(item, "sku") && <p>품번 <bdi>{item.sku}</bdi></p>}
        </article>)}
      </div>
      {!result.items.length && <p role="status">
        {query.q ? "검색 조건에 맞는 상품이 없습니다." : "아직 등록된 상품이 없습니다."}
      </p>}
      <nav aria-label="상품 페이지">
        <button disabled={result.page <= 1}
          onClick={() => setQuery({ ...query, page: result.page - 1 })}>이전</button>
        <span aria-live="polite">{result.page} 페이지</span>
        <button disabled={!result.has_next}
          onClick={() => setQuery({ ...query, page: result.page + 1 })}>다음</button>
      </nav>
    </>}
  </>;
}

function Supply() {
  const [mode, setMode] = useState("catalog");
  const [client, setClient] = useState(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    connectSupply().then(setClient, () => setFailed(true));
  }, []);
  return <>
    <header><strong>Nuages</strong><span>Supply</span></header>
    <main>
      <div className="catalog-heading">
        <h1>상품 카탈로그</h1>
        <div role="group" aria-label="API 버전">
          {["names", "catalog"].map(key =>
            <button key={key} aria-pressed={mode === key} onClick={() => setMode(key)}>
              {operations[key].headers["API-Version"]}
            </button>)}
        </div>
      </div>
      {failed ? <p role="alert" className="error">
        Supply 서버에 연결할 수 없습니다. 서버 주소와 클라이언트 생성 버전을 확인하세요.
      </p> : client ? <Catalog key={mode} client={client} mode={mode} /> :
        <p role="status">API 명세를 확인하고 있습니다.</p>}
    </main>
  </>;
}

createRoot(document.getElementById("root")).render(<Supply />);
