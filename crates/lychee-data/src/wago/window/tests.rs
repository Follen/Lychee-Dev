use super::*;
use crate::wago::{BuildFilter, Filters};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader},
    net::TcpListener,
    num::{NonZeroU8, NonZeroU32},
    thread,
};

fn query() -> Query {
    Query {
        filters: Filters::default(),
        first_page: NonZeroU32::MIN,
        pages: NonZeroU8::new(2).unwrap(),
    }
}
fn row(id: u64) -> Value {
    json!({"id":id.to_string(),"push_id":"-1","record_id":"7","build":"71346","table_name":"SpellName","status":1,"created_at":"2024-02-29 01:02:03","region_id":"92","locale":"enUS","data":[7,"A & B"],"search_text":"private index"})
}
fn page(number: u32, last: u32, total: u64, rows: Vec<Value>) -> Value {
    json!({"component":"Hotfixes","props":{"hotfixes":{"current_page":number,"last_page":last,"total":total,"per_page":2,"next_page_url":(number<last).then(||format!("/hotfixes?page={}",number+1)), "data":rows}}})
}
fn html(v: Value) -> String {
    format!(
        r#"<html><div id="app" data-page="{}"></div></html>"#,
        v.to_string().replace('&', "&amp;").replace('"', "&quot;")
    )
}
const BASE: &str = "https://wago.tools";
#[test]
fn inertia_html_accepts_attribute_order_entities_and_physical_duplicates() {
    let mut second = row(1);
    second["status"] = json!(2);
    second["region_id"] = json!(1);
    let first = row(u64::MAX);
    let doc = page(1, 1, 2, vec![first, second]);
    let escaped = doc
        .to_string()
        .replace('&', "&amp;")
        .replace('"', "&#x22;")
        .replace("A &amp; B", "A &amp; B&#33;&nbsp;&apos;&lt;&gt;");
    let text = format!(
        "<!-- <div id='app' data-page='bad'> --><script>let x=\"<div id='app' data-page='bad'>\";</script><div hidden data-page='{escaped}' class='a > b' id = 'app'>"
    );
    let p = parse_page(&text, BASE, None).unwrap();
    assert_eq!(p.data.len(), 2);
    assert_eq!(p.data[0].id, u64::MAX);
    assert_eq!(p.data[0].push_id, -1);
    assert_eq!(p.data[0].data[1], "A & B!\u{a0}'<>");
    assert_eq!(p.data[0].record_id, p.data[1].record_id);
    assert_ne!(p.data[0].region_id, p.data[1].region_id);
    assert!(
        serde_json::to_value(&p.data[0])
            .unwrap()
            .get("search_text")
            .is_none()
    );
    assert!(parse_page(&html(page(2, 1, 3, vec![])), BASE, None).is_ok());
}
#[test]
fn malformed_bootstrap_and_pagination_fail_closed() {
    let ok = page(1, 2, 3, vec![row(1)]);
    for (key, value) in [("component", json!("Other")), ("props", Value::Null)] {
        let mut bad = ok.clone();
        bad[key] = value;
        assert!(parse_page(&html(bad), BASE, None).is_err());
    }
    assert!(parse_page("<div class='app'></div>", BASE, None).is_err());
    for (key, value) in [
        ("id", json!("18446744073709551616")),
        ("push_id", json!(-2147483649_i64)),
        ("status", json!(256)),
        ("build", json!(-1)),
        ("region_id", json!("NaN")),
        ("record_id", json!("4294967296")),
    ] {
        let mut bad = ok.clone();
        bad["props"]["hotfixes"]["data"][0][key] = value;
        assert!(parse_page(&html(bad), BASE, None).is_err(), "{key}");
    }
    for key in [
        "data",
        "id",
        "record_id",
        "status",
        "build",
        "table_name",
        "push_id",
        "created_at",
    ] {
        let mut bad = ok.clone();
        bad["props"]["hotfixes"]["data"][0]
            .as_object_mut()
            .unwrap()
            .remove(key);
        assert!(parse_page(&html(bad), BASE, None).is_err(), "{key}");
    }
    for (key, value) in [
        ("current_page", json!(0)),
        ("last_page", json!(0)),
        ("per_page", json!(257)),
        ("total", json!(0)),
        ("next_page_url", Value::Null),
        (
            "next_page_url",
            json!("https://evil.invalid/hotfixes?page=2"),
        ),
        ("next_page_url", json!("/hotfixes?page=3")),
        ("next_page_url", json!("/hotfixes?search=x&page=2")),
        ("next_page_url", json!("/else?page=2")),
    ] {
        let mut bad = ok.clone();
        bad["props"]["hotfixes"][key] = value;
        assert!(parse_page(&html(bad), BASE, None).is_err(), "{key}");
    }
}

#[test]
fn narrowing_prioritizes_contiguous_selective_terms() {
    let mut f = Filters {
        push_id: Some(114835),
        build: Some(BuildFilter::Number(71346)),
        table: Some("SpellName".into()),
        ..Default::default()
    };
    assert_eq!(f.effective_search().unwrap(), "114835");
    f.locale = Some(crate::casc::Locale::EnUs);
    assert_eq!(f.effective_search().unwrap(), "enUS 114835");
    f.push_id = Some(-1);
    assert_eq!(f.effective_search().unwrap(), "71346 SpellName");
    f.record_id = Some(4);
    assert_eq!(f.effective_search().unwrap(), "4 71346 SpellName");
    f.search = Some(" raw ".into());
    assert_eq!(f.effective_search().unwrap(), " raw ");
}

fn server(responses: Vec<(u32, String)>) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        for (number, body) in responses {
            let (mut socket, _) = listener.accept().unwrap();
            let headers: Vec<_> = BufReader::new(&socket)
                .lines()
                .map_while(std::result::Result::ok)
                .take_while(|s| !s.is_empty())
                .collect();
            assert_eq!(headers[0], format!("GET /hotfixes?page={number} HTTP/1.1"));
            assert!(
                headers
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case("accept: text/html,application/xhtml+xml"))
            );
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            )
            .unwrap();
        }
    });
    (base, handle)
}

#[tokio::test]
async fn retries_drift_once_and_preserves_new_window_order() {
    let a = html(page(1, 2, 3, vec![row(1), row(2)]));
    let b = html(page(2, 2, 3, vec![row(2)]));
    let c = html(page(1, 2, 3, vec![row(9), row(8)]));
    let d = html(page(2, 2, 3, vec![row(7)]));
    let (base, handle) = server(vec![(1, a.clone()), (2, b.clone()), (1, c), (2, d)]);
    let out = lookup_with_base_url(None, &query(), Freshness::Cached, &base)
        .await
        .unwrap();
    handle.join().unwrap();
    assert_eq!(
        out.records.iter().map(|h| h.row.id).collect::<Vec<_>>(),
        [9, 8, 7]
    );
    assert!(out.complete);
    for bad in [
        b,
        html(page(2, 1, 3, vec![])),
        html(page(2, 2, 4, vec![row(4)])),
        html(page(1, 2, 3, vec![row(5)])),
    ] {
        let (base, handle) = server(vec![
            (1, a.clone()),
            (2, bad.clone()),
            (1, a.clone()),
            (2, bad),
        ]);
        assert!(
            matches!(lookup_with_base_url(None,&query(),Freshness::Cached,&base).await,Err(Error::Protocol(reason)) if reason.contains("drift"))
        );
        handle.join().unwrap();
    }
}
fn identity(base: &str) -> Identity {
    Identity {
        magic: "LYCWAG01".into(),
        parser_version: 1,
        base_url: base.into(),
        effective_search: None,
        first_page: 1,
        pages: 2,
    }
}

#[tokio::test]
async fn refuses_a_page_larger_than_eight_mib_before_reading_it() {
    let socket = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let base = format!("http://{}", socket.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut stream, _) = socket.accept().unwrap();
        let _headers: Vec<_> = BufReader::new(&stream)
            .lines()
            .map_while(std::result::Result::ok)
            .take_while(|line| !line.is_empty())
            .collect();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
            (8 << 20) + 1
        )
        .unwrap();
    });
    assert!(matches!(
        lookup_with_base_url(None, &query(), Freshness::Cached, &base).await,
        Err(Error::Limit(_))
    ));
    server.join().unwrap();
}

#[tokio::test]
async fn retries_share_byte_and_time_budgets() {
    let a = html(page(1, 2, 3, vec![row(1)]));
    let b = html(page(2, 2, 3, vec![row(1)]));
    let size = a.len() + b.len();
    let (base, handle) = server(vec![(1, a.clone()), (2, b), (1, a)]);
    assert!(matches!(
        fetch(identity(&base), &Url::parse(&base).unwrap(), size).await,
        Err(Error::Limit(_))
    ));
    handle.join().unwrap();
    assert_eq!(crate::wago::QUERY_TIMEOUT, Duration::from_secs(60));
    assert!(matches!(
        with_deadline(
            Duration::from_millis(5),
            std::future::pending::<Result<()>>()
        )
        .await,
        Err(Error::Timeout("Wago hotfix query"))
    ));
}
#[tokio::test]
async fn cache_replays_unfiltered_rows_refreshes_expiry_and_repairs_corruption() {
    let root = tempfile::tempdir().unwrap();
    let (base, handle) = server(
        (1..=4)
            .map(|id| (1, html(page(1, 1, 1, vec![row(id)]))))
            .collect(),
    );
    let args = query();
    let lookup = |q: &Query, freshness| {
        let q = q.clone();
        let base = &base;
        let root = root.path();
        async move {
            lookup_with_base_url(Some(root), &q, freshness, base)
                .await
                .unwrap()
        }
    };
    let first = lookup(&args, Freshness::Cached).await;
    assert!(!first.from_cache);
    let mut filtered = args.clone();
    filtered.filters.status = Some(3);
    let hit = lookup(&filtered, Freshness::Cached).await;
    assert!(hit.from_cache && hit.records.is_empty() && hit.rows_examined == 1);
    assert_eq!(lookup(&args, Freshness::Refresh).await.records[0].row.id, 2);
    let id = identity(&base);
    let path = id.path(root.path()).unwrap();
    let mut saved = Window::read(&path, &id, &Url::parse(&base).unwrap()).unwrap();
    saved.fetched_at_unix -= 301;
    saved.save(&path).unwrap();
    assert_eq!(lookup(&args, Freshness::Cached).await.records[0].row.id, 3);
    fs::write(path, b"corrupt").unwrap();
    assert_eq!(lookup(&args, Freshness::Cached).await.records[0].row.id, 4);
    handle.join().unwrap();
}

#[test]
fn read_only_mode_cannot_initialize_wago_cache() {
    const CHILD: &str = "LYCHEE_TEST_READ_ONLY_WAGO";
    if let Some(root) = std::env::var_os(CHILD) {
        lychee_core::set_read_only_mode(true);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let path = PathBuf::from(root);
        let res = rt.block_on(lookup_with_base_url(
            Some(&path),
            &query(),
            Freshness::Cached,
            BASE,
        ));
        assert!(matches!(res, Err(Error::Missing(_))));
        assert!(!path.exists());
    } else {
        let root = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "wago::window::tests::read_only_mode_cannot_initialize_wago_cache",
            ])
            .env(CHILD, root.path().join("missing"))
            .status()
            .unwrap();
        assert!(status.success());
    }
}
