"""symbol / 参数校验（B7 在 sidecar 侧的落实）。"""

from zimu_datafetch.symbols import infer_kind


def test_bare_code_rejected(client):
    r = client.get("/quote", params={"codes": "600519"})
    assert r.status_code == 400
    body = r.json()["error"]
    assert body["code"] == "BAD_SYMBOL"
    assert "市场前缀" in body["message"]
    assert body["detail"]["input"] == "600519"


def test_prefix_case_insensitive(client):
    r = client.get("/quote", params={"codes": "SH600519"})
    assert r.status_code == 200
    assert r.json()["quotes"][0]["symbol"] == "sh600519"


def test_bad_length_rejected(client):
    for bad in ("sh600", "sh6005199", "us600519", "sha0519", ""):
        r = client.get("/quote", params={"codes": bad or "x"})
        assert r.status_code == 400, bad


def test_codes_empty(client):
    r = client.get("/quote", params={"codes": " , "})
    assert r.status_code == 400
    assert r.json()["error"]["code"] == "BAD_PARAMS"


def test_kind_illegal(client):
    r = client.get("/kline/sh600519", params={"kind": "zzz"})
    assert r.status_code == 400
    assert r.json()["error"]["code"] == "BAD_PARAMS"


def test_bj_routes_as_stock(client):
    # ADR-0026 第一步：北交所并入 stock 日线链（新浪/东财覆盖；baostock 不覆盖，
    # 由兜底链自然跳过）。市场前缀仍必须显式给出（B7 不变）。
    r = client.get("/kline/bj830799")
    assert r.status_code == 200
    body = r.json()
    assert body["kind"] == "stock"
    assert body["kind_routed"] == "inferred"
    assert body["adjusted"] == "qfq"


def test_infer_kind_segments():
    # 号段路由只在市场已知的前提下决定类型链，不参与业务口径
    assert infer_kind("bj920953") == "stock"
    assert infer_kind("bj833171") == "stock"
    assert infer_kind("bj430047") == "stock"
    assert infer_kind("sh600519") == "stock"
    assert infer_kind("sz002594") == "stock"
    assert infer_kind("sh510300") == "etf"
    assert infer_kind("sz159915") == "etf"
    assert infer_kind("sh113650") == "cb"
    assert infer_kind("sh000300") == "index"
    assert infer_kind("sz399001") == "index"


def test_date_formats(client):
    ok = client.get("/kline/sh600519", params={"start": "20260901", "end": "2026-10-28"})
    assert ok.status_code == 200
    assert ok.json()["start"] == "2026-09-01"
    for bad in ("2026-13-99", "20261301", "0901", "abc"):
        r = client.get("/kline/sh600519", params={"start": bad})
        assert r.status_code == 400, bad


def test_start_after_end(client):
    r = client.get("/kline/sh600519", params={"start": "2026-10-28", "end": "2026-10-01"})
    assert r.status_code == 400
    assert "晚于" in r.json()["error"]["message"]
