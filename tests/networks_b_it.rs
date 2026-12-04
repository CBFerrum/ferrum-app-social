//! The network descriptions of docs/connectors (the second batch), each against a fake of the network's documented API.
//!
//! One real PostgreSQL (`FERRUM_SOCIAL_TEST_DATABASE_URL`, reset first), one booted kernel with the Social app, and for
//! each network a fake service on 127.0.0.1 that answers in the shapes of that network's public documentation and
//! CHECKS what it is sent (credentials, headers, bodies, the order of the steps). Each description is the file's own with
//! its hosts replaced by the fake's address. None of this runs against the real networks: a first connection to each is
//! the first time its real answers are read.
//!
//! `NETS=telegram,discord cargo test --test networks_b_it` runs some of them.

#![allow(dead_code)]

use chrono::{Duration, Utc};
use ferrum_kernel::connections::ConnectionInput;
use ferrum_kernel::tenant::NewTenant;
use ferrum_kernel::{Ctx, Db, DbConfig, Doc, HookRegistry, Kernel, KernelSettings, ListQuery};
use ferrum_meta::Catalog;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

mod common;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nCAT-PICTURE";
const MP4: &[u8] = b"\x00\x00\x00\x18ftypmp42VIDEO-BYTES";

fn obj(v: Value) -> Doc {
    v.as_object().cloned().unwrap()
}

fn uid(v: &Value) -> Uuid {
    v.as_str().unwrap_or_else(|| panic!("not an id: {v}")).parse().unwrap()
}

fn example(name: &str) -> String {
    std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("docs/connectors/{name}.json"))).unwrap()
}

// ───────────── shape ─────────────

const NETWORKS: [&str; 19] = [
    "telegram",
    "discord",
    "slack",
    "wordpress",
    "medium",
    "devto",
    "hashnode",
    "tumblr",
    "lemmy",
    "vk",
    "twitch",
    "kick",
    "dribbble",
    "whop",
    "mewe",
    "listmonk",
    "moltbook",
    "tiktok_business",
    "farcaster",
];

#[test]
fn the_descriptions_are_ones_the_platform_takes() {
    // On a thread with the stack the server's workers have: the larger descriptions are deep for the default 2 MB.
    std::thread::Builder::new().stack_size(16 << 20).spawn(shapes).unwrap().join().unwrap();
}

fn shapes() {
    for name in NETWORKS {
        let Ok(text) = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("docs/connectors/{name}.json"))) else {
            continue;
        };
        let d: ferrum_kernel::connections::Description = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(d.problem(), None, "{name}");
        assert!(d.apps.iter().any(|a| a == "social") && d.operations.contains_key("publish"), "{name}");
        let social = &d.meta.as_ref().unwrap_or_else(|| panic!("{name} says what its network takes"))["social"];
        assert!(social["name"].is_string() && social["kinds"].is_array(), "{name}");
        // Social's own reading of the rules (which refuses a key it does not know) is the `rules` action, in each scenario.
    }
}

// ───────────── the fakes ─────────────

#[derive(Clone, Debug)]
struct Req {
    method: String,
    /// Path and query, as sent.
    target: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

impl Req {
    fn path(&self) -> &str {
        self.target.split('?').next().unwrap_or_default()
    }
    fn query(&self) -> HashMap<String, String> {
        form(self.target.split_once('?').map(|(_, q)| q).unwrap_or_default()).into_iter().collect()
    }
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
    fn form(&self) -> HashMap<String, String> {
        form(&self.text()).into_iter().collect()
    }
    fn header(&self, name: &str) -> &str {
        self.headers.get(name).map(String::as_str).unwrap_or_default()
    }
    /// The parts of a multipart body: (name, filename, content type, content).
    fn parts(&self) -> Vec<Part> {
        let kind = self.header("content-type");
        let Some(boundary) = kind.split("boundary=").nth(1) else { return vec![] };
        let body = self.body.clone();
        let marker = format!("--{boundary}").into_bytes();
        let mut out = vec![];
        let mut at = 0;
        let mut starts = vec![];
        while let Some(p) = find(&body[at..], &marker) {
            starts.push(at + p);
            at += p + marker.len();
        }
        for w in starts.windows(2) {
            let chunk = &body[w[0] + marker.len()..w[1]];
            let Some(split) = find(chunk, b"\r\n\r\n") else { continue };
            let head = String::from_utf8_lossy(&chunk[..split]).to_string();
            let mut content = chunk[split + 4..].to_vec();
            if content.ends_with(b"\r\n") {
                content.truncate(content.len() - 2);
            }
            let field = |what: &str| head.split(what).nth(1).and_then(|r| r.split('"').next()).map(str::to_string);
            let kind = head.lines().find_map(|l| l.strip_prefix("Content-Type: ").or(l.strip_prefix("content-type: "))).map(str::to_string);
            out.push(Part { name: field("name=\"").unwrap_or_default(), filename: field("filename=\""), kind, content });
        }
        out
    }
    fn part(&self, name: &str) -> Option<Part> {
        self.parts().into_iter().find(|p| p.name == name)
    }
}

#[derive(Clone, Debug)]
struct Part {
    name: String,
    filename: Option<String>,
    kind: Option<String>,
    content: Vec<u8>,
}

impl Part {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.content).to_string()
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn form(q: &str) -> Vec<(String, String)> {
    reqwest::Url::parse(&format!("http://f/?{q}")).unwrap().query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect()
}

enum Resp {
    Answer(u16, Vec<(String, String)>, String),
    /// The connection is closed without an answer: the request was received, and the sender never learns what came of it.
    Lost,
}

fn ok(v: Value) -> Resp {
    Resp::Answer(200, vec![], v.to_string())
}

fn status(code: u16, v: Value) -> Resp {
    Resp::Answer(code, vec![], v.to_string())
}

fn with_headers(code: u16, headers: &[(&str, &str)], body: &str) -> Resp {
    Resp::Answer(code, headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), body.to_string())
}

/// A fake service: every request it was sent, in order, and the address it answers on.
#[derive(Clone)]
struct Fake {
    base: String,
    log: Arc<Mutex<Vec<Req>>>,
}

impl Fake {
    fn seen(&self) -> Vec<Req> {
        self.log.lock().unwrap().clone()
    }
    /// The requests whose path starts with `prefix` (after any `strip`), oldest first.
    fn to(&self, method: &str, contains: &str) -> Vec<Req> {
        self.seen().into_iter().filter(|r| r.method == method && r.path().contains(contains)).collect()
    }
    fn clear(&self) {
        self.log.lock().unwrap().clear();
    }
    /// "METHOD path" of every request, in order.
    fn order(&self) -> Vec<String> {
        self.seen().iter().map(|r| format!("{} {}", r.method, r.path())).collect()
    }
}

async fn fake(mut handler: impl FnMut(&Req) -> Resp + Send + 'static) -> Fake {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let log: Arc<Mutex<Vec<Req>>> = Arc::default();
    let handler: Arc<Mutex<Box<dyn FnMut(&Req) -> Resp + Send>>> = Arc::new(Mutex::new(Box::new(move |r| handler(r))));
    let logged = log.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else { return };
            let (handler, log) = (handler.clone(), logged.clone());
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 16384];
                loop {
                    let n = s.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(end) = find(&buf, b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
                        let len = head.lines().find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                        if buf.len() >= end + 4 + len {
                            break;
                        }
                    }
                }
                let end = find(&buf, b"\r\n\r\n").unwrap_or(buf.len());
                let head = String::from_utf8_lossy(&buf[..end]).to_string();
                let body = buf.get(end + 4..).unwrap_or_default().to_vec();
                let mut lines = head.lines();
                let mut first = lines.next().unwrap_or_default().split_whitespace();
                let (method, target) = (first.next().unwrap_or_default().to_string(), first.next().unwrap_or("/").to_string());
                let headers: HashMap<String, String> =
                    lines.filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))).collect();
                // (round five) What a network pulls by address, it pulls before it answers.
                common::pull_all(&format!("{target} {}", String::from_utf8_lossy(&body))).await;
                let req = Req { method, target, headers, body };
                log.lock().unwrap().push(req.clone());
                let answer = (handler.lock().unwrap())(&req);
                match answer {
                    Resp::Lost => {
                        let _ = s.shutdown().await;
                    }
                    Resp::Answer(code, extra, reply) => {
                        let mut out =
                            format!("HTTP/1.1 {code} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n", reply.len());
                        for (k, v) in extra {
                            out.push_str(&format!("{k}: {v}\r\n"));
                        }
                        out.push_str(&format!("\r\n{reply}"));
                        let _ = s.write_all(out.as_bytes()).await;
                    }
                }
            });
        }
    });
    Fake { base: format!("http://127.0.0.1:{port}"), log }
}

#[derive(Default)]
struct MemFiles(Mutex<HashMap<String, Vec<u8>>>);

#[async_trait::async_trait]
impl ferrum_kernel::files::FileStore for MemFiles {
    async fn put(&self, key: &str, data: &[u8]) -> ferrum_kernel::Result<()> {
        self.0.lock().unwrap().insert(key.to_string(), data.to_vec());
        Ok(())
    }
    async fn get(&self, key: &str) -> ferrum_kernel::Result<Vec<u8>> {
        self.0.lock().unwrap().get(key).cloned().ok_or_else(|| ferrum_kernel::Error::NotFound("object".into()))
    }
    async fn get_range(&self, key: &str, range: std::ops::Range<u64>) -> ferrum_kernel::Result<Vec<u8>> {
        let all = self.get(key).await?;
        Ok(all[(range.start as usize).min(all.len())..(range.end as usize).min(all.len())].to_vec())
    }
    async fn delete(&self, key: &str) -> ferrum_kernel::Result<()> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

// ───────────── the workspace ─────────────

struct T {
    k: Arc<Kernel>,
    tenant: Uuid,
    admin: Ctx,
    manager: Ctx,
    author: Ctx,
    approver: Ctx,
    brand: Uuid,
    png: Value,
    mp4: Value,
}

impl T {
    async fn insert(&self, ctx: &Ctx, entity: &str, v: Value) -> Doc {
        self.k.insert(ctx, entity, obj(v)).await.unwrap_or_else(|e| panic!("insert {entity}: {e:?}"))
    }
    async fn get(&self, entity: &str, id: Uuid) -> Doc {
        self.k.get(&self.admin, entity, id, false).await.unwrap_or_else(|e| panic!("get {entity}: {e:?}"))
    }
    async fn rows(&self, entity: &str, filters: Value) -> Vec<Doc> {
        let q = ListQuery { filters: ferrum_kernel::query::parse_filters(&filters).unwrap(), limit: Some(200), ..Default::default() };
        self.k.list(&self.admin, entity, &q).await.unwrap().rows
    }
    async fn user(&self, email: &str, roles: &[&str]) -> Ctx {
        let roles: Vec<String> = roles.iter().map(|r| r.to_string()).collect();
        let id = self.k.create_user(&self.admin, email, email, Some("Correct-Horse-9"), &roles, false).await.expect("user");
        let s = self.k.login("brands", email, "Correct-Horse-9").await.expect("login");
        self.k.load_ctx(self.tenant, id, Some(s.token_version), "it".into()).await.expect("ctx")
    }
    /// The upkeep seven hours on: what reads numbers has come due.
    async fn later_upkeep(&self) {
        self.upkeep().await;
        ferrum_app_social::maintenance_at(&self.k, self.tenant, Utc::now() + Duration::hours(12)).await.expect("upkeep");
        self.work().await;
    }
    async fn work(&self) {
        loop {
            let mut tx = self.k.db.system_tx().await.unwrap();
            sqlx::query("update job set run_at = now() where status = 'queued' and kind like 'social.%'").execute(&mut *tx).await.unwrap();
            tx.commit().await.unwrap();
            if self.k.run_jobs_once(4).await.unwrap() == 0 {
                break;
            }
        }
    }
    async fn upkeep(&self) {
        let now = Utc::now() + Duration::hours(3);
        ferrum_app_social::maintenance_at(&self.k, self.tenant, now).await.expect("upkeep");
        self.work().await;
        ferrum_app_social::maintenance_at(&self.k, self.tenant, now).await.expect("upkeep settles");
    }
    async fn act(&self, who: &Ctx, entity: &str, id: Uuid, action: &str, params: Value) -> ferrum_kernel::Result<Value> {
        self.k.run_action(who, entity, id, action, params).await
    }
    /// Signs in as `code` stands for at the fake provider; gives the address the browser was sent to.
    async fn sign_in(&self, conn: Uuid, code: &str) -> reqwest::Url {
        let session = Uuid::now_v7();
        let url = reqwest::Url::parse(&self.k.connect_start(&self.admin, conn, session).await.unwrap()).unwrap();
        let state = url.query_pairs().find(|(k, _)| k == "state").unwrap().1.to_string();
        self.k.connect_finish(&self.admin, session, &state, Some(code), None).await.unwrap();
        url
    }
    /// A connection from the file `file`, its hosts (`from` → the fake's address) put where the real ones are.
    async fn connect(&self, name: &str, file: &str, hosts: &[(&str, &str)], secrets: Value, edit: impl FnOnce(&mut Value)) -> Uuid {
        let mut text = example(file);
        for (from, to) in hosts {
            text = text.replace(from, to);
        }
        let mut d: Value = serde_json::from_str(&text).unwrap();
        edit(&mut d);
        let input: ConnectionInput =
            serde_json::from_value(json!({"name": name, "label": name, "description": d, "secrets": secrets, "enabled": true})).unwrap();
        self.k.save_connection_def(&self.admin, None, &input).await.unwrap_or_else(|e| panic!("{name}: {e:?}"))
    }
    /// An account on the connection, its id on the network picked from what the sign-in reaches (`reachable`, `choose`).
    async fn account(&self, name: &str, handle: &str, conn: Uuid, network_id: &str) -> Uuid {
        let a = uid(&self
            .insert(
                &self.manager,
                "SocialAccount",
                json!({"account_name": name, "brand": self.brand.to_string(), "handle": handle, "connection": conn.to_string()}),
            )
            .await["id"]);
        let reached = self.act(&self.manager, "SocialAccount", a, "reachable", Value::Null).await.unwrap_or_else(|e| panic!("{name}: reachable: {e:?}"));
        assert!(reached["accounts"].as_array().unwrap().iter().any(|x| x["id"] == network_id), "{name}: the sign-in reaches {network_id}: {reached}");
        self.act(&self.manager, "SocialAccount", a, "choose", json!({"picked": [network_id]})).await.unwrap_or_else(|e| panic!("{name}: choose: {e:?}"));
        let row = self.get("SocialAccount", a).await;
        assert_eq!(row["network_id"], network_id, "{name}");
        a
    }
    /// A post to `targets` (each `{account, kind?, settings?}`), saved, sent for review and approved.
    async fn post(&self, text: &str, targets: Vec<Value>, extra: Value) -> Uuid {
        let targets = titled(targets);
        let mut p = json!({"headline": "Spring launch", "brand": self.brand.to_string(), "text": text,
                           "scheduled_at": (Utc::now() + Duration::hours(1)).to_rfc3339(), "targets": targets});
        for (k, v) in extra.as_object().unwrap() {
            p[k] = v.clone();
        }
        let id = uid(&self.insert(&self.author, "SocialPost", p).await["id"]);
        self.act(&self.author, "SocialPost", id, "send_for_review", Value::Null).await.unwrap_or_else(|e| panic!("send_for_review: {e:?}"));
        self.k.decide_approval(&self.approver, "SocialPost", id, true, None).await.unwrap();
        id
    }
    /// The same, refused at review: what it said.
    async fn refused(&self, text: &str, targets: Vec<Value>, extra: Value) -> String {
        let targets = titled(targets);
        let mut p = json!({"headline": "Spring launch", "brand": self.brand.to_string(), "text": text,
                           "scheduled_at": (Utc::now() + Duration::hours(1)).to_rfc3339(), "targets": targets});
        for (k, v) in extra.as_object().unwrap() {
            p[k] = v.clone();
        }
        let id = uid(&self.insert(&self.author, "SocialPost", p).await["id"]);
        self.act(&self.author, "SocialPost", id, "send_for_review", Value::Null).await.unwrap_err().to_string()
    }
    /// Sends it and gives its publication on the account.
    async fn out(&self, post: Uuid, account: Uuid) -> Doc {
        self.upkeep().await;
        let p = self.publication(post, account).await;
        assert!(p["sent_at"].is_string(), "it did not go out: {:?} / {:?}", p["failure"], self.get("SocialPost", post).await["failure"]);
        p
    }
    async fn publication(&self, post: Uuid, account: Uuid) -> Doc {
        self.rows("SocialPublication", json!({"post": post.to_string()})).await.into_iter().find(|p| uid(&p["account"]) == account).expect("a publication")
    }
    /// What the account's network takes and asks, as Social reads the description's `meta.social`.
    async fn rules(&self, account: Uuid) -> Value {
        let r = self.act(&self.author, "SocialAccount", account, "rules", Value::Null).await.unwrap_or_else(|e| panic!("rules: {e:?}"));
        r["rules"].clone()
    }
    async fn delete_remote(&self, publication: &Doc) {
        self.act(&self.manager, "SocialPublication", uid(&publication["id"]), "delete_remote", Value::Null).await.unwrap_or_else(|e| panic!("delete: {e:?}"));
    }
    fn media(&self, which: &Value, alt: &str) -> Value {
        json!({"item": 1, "file": which["url"], "alt": alt})
    }
}

/// Standard base64, for checking a basic-auth header.
fn b64(bytes: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// (round four) The title is a post's (or an account's) own field, not a setting: what a test writes as a `title` or
/// `subject` answer is given as the account's own title.
fn titled(targets: Vec<Value>) -> Vec<Value> {
    targets
        .into_iter()
        .map(|mut t| {
            if let Some(v) = t["settings"].as_object_mut().and_then(|s| s.remove("title").or_else(|| s.remove("subject"))) {
                t["title"] = v;
            }
            t
        })
        .collect()
}

fn target(account: Uuid) -> Value {
    json!({"account": account.to_string()})
}

fn target_with(account: Uuid, kind: &str, settings: Value) -> Value {
    json!({"account": account.to_string(), "kind": kind, "settings": settings})
}

fn wanted(name: &str) -> bool {
    std::env::var("NETS").map(|n| n.split(',').any(|x| x.trim() == name)).unwrap_or(true)
}

#[test]
fn the_networks_end_to_end() {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().thread_stack_size(16 << 20).build().unwrap();
    rt.block_on(async { tokio::spawn(scenario()).await.unwrap() });
}

async fn scenario() {
    let url = std::env::var("FERRUM_SOCIAL_TEST_DATABASE_URL").unwrap_or_else(|_| "postgres://ferrum:ferrum@localhost:5432/ferrum_social_test".into());
    let db = Db::connect(DbConfig { url: url.clone(), max_connections: 16, ..Default::default() }).await.expect("connect");
    sqlx::raw_sql("drop schema if exists vault cascade; drop schema if exists public cascade; create schema public;").execute(&db.pool).await.expect("reset");
    // The vault, opened as a server opens it (its credential slot, from the address's password), once migrated.
    let opener = ferrum_kernel::vault::Opener {
        database_url: url,
        file: "/nonexistent/root.key".into(),
        kdf: ferrum_kernel::vault::Kdf { m_kib: 64, t: 1, p: 1 },
        ..Default::default()
    };
    ferrum_kernel::vault::open(&db, opener, false).await.expect("the vault");
    let mut packages = ferrum_domain::packages().expect("platform packages");
    packages.extend(ferrum_app_social::packages().expect("app packages"));
    let mut hooks = HookRegistry::default();
    ferrum_domain::register(&mut hooks);
    // As the server registers it.
    hooks.app("social", &[], ferrum_app_social::register);
    let settings = KernelSettings { connection_hosts: vec!["127.0.0.1".into()], public_url: Some(common::start().await), ..Default::default() };
    let k = Kernel::boot(db, Catalog::from_packages(packages).unwrap(), hooks, settings, None).await.expect("boot");
    let store: Arc<MemFiles> = Arc::default();
    k.set_file_store(store.clone());
    let _ = common::FILES.set(store);
    let _ = common::KERNEL.set(k.clone());
    ferrum_domain::maintenance(&k).await.expect("partitions");
    let tenant = k
        .create_tenant(NewTenant {
            slug: "brands".into(),
            name: "Brands".into(),
            admin_email: "admin@brands.test".into(),
            admin_password: "Correct-Horse-9".into(),
            admin_name: None,
            packages: vec!["social".into()],
            settings: Some(json!({"timezone": "UTC"})),
        })
        .await
        .expect("tenant");
    let session = k.login("brands", "admin@brands.test", "Correct-Horse-9").await.expect("login");
    let admin = k.load_ctx(tenant, session.user, Some(session.token_version), "it".into()).await.expect("ctx");
    let mut t = T {
        k: k.clone(),
        tenant,
        admin: admin.clone(),
        manager: admin.clone(),
        author: admin.clone(),
        approver: admin,
        brand: Uuid::nil(),
        png: Value::Null,
        mp4: Value::Null,
    };
    t.author = t.user("author@brands.test", &["Social Author"]).await;
    t.approver = t.user("approver@brands.test", &["Social Approver"]).await;
    t.manager = t.user("manager@brands.test", &["Social Manager"]).await;
    t.brand = uid(&t.insert(&t.manager, "SocialBrand", json!({"brand_name": "Northwind"})).await["id"]);
    t.png = t.k.store_file(&t.author, None, "cat.png", "image/png", PNG).await.unwrap();
    t.mp4 = t.k.store_file(&t.author, None, "clip.mp4", "video/mp4", MP4).await.unwrap();

    if wanted("telegram") {
        telegram(&t).await;
    }
    if wanted("discord") {
        discord(&t).await;
    }
    if wanted("slack") {
        slack(&t).await;
    }
    if wanted("wordpress") {
        wordpress(&t).await;
        wordpress_inbox(&t).await;
        wordpress_numbers(&t).await;
    }
    if wanted("medium") {
        medium(&t).await;
    }
    if wanted("devto") {
        devto(&t).await;
        devto_numbers(&t).await;
    }
    if wanted("hashnode") {
        hashnode(&t).await;
    }
    if wanted("tumblr") {
        tumblr(&t).await;
        tumblr_inbox(&t).await;
    }
    if wanted("lemmy") {
        lemmy(&t).await;
        lemmy_inbox(&t).await;
        inbox_acts(&t).await;
        inbox_acts_faults(&t).await;
    }
    if wanted("vk") {
        vk(&t).await;
    }
    if wanted("twitch") {
        twitch(&t).await;
    }
    if wanted("kick") {
        kick(&t).await;
    }
    if wanted("dribbble") {
        dribbble(&t).await;
    }
    if wanted("whop") {
        whop(&t).await;
    }
    if wanted("mewe") {
        mewe(&t).await;
    }
    if wanted("listmonk") {
        listmonk(&t).await;
    }
    if wanted("moltbook") {
        moltbook(&t).await;
    }
    if wanted("tiktok_business") {
        tiktok_business(&t).await;
    }
    if wanted("farcaster") {
        farcaster(&t).await;
        farcaster_inbox(&t).await;
    }
}

// ───────────── Telegram ─────────────

const TG_TOKEN: &str = "123456:ABC-def_token";

async fn telegram(t: &T) {
    // Bot API shapes (core.telegram.org/bots/api): every method under /bot<token>/, JSON or multipart in, `{ok, result}` or
    // `{ok: false, error_code, description}` out.
    let sent: Arc<Mutex<Vec<Value>>> = Arc::default();
    let lose_next: Arc<Mutex<Option<String>>> = Arc::default();
    let (s2, l2) = (sent.clone(), lose_next.clone());
    let net = fake(move |r| {
        let Some(rest) = r.path().strip_prefix(&format!("/bot{TG_TOKEN}/")) else {
            return status(401, json!({"ok": false, "error_code": 401, "description": "Unauthorized"}));
        };
        let mut sent = s2.lock().unwrap();
        let mut message = |chat: &str, extra: Value| -> Resp {
            if chat == "-999" {
                return status(400, json!({"ok": false, "error_code": 400, "description": "Bad Request: chat not found"}));
            }
            let id = 100 + sent.len() as i64;
            let mut m = json!({"message_id": id, "chat": chat});
            m.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            sent.push(m);
            if l2.lock().unwrap().as_deref() == Some(extra["text"].as_str().unwrap_or("")) {
                *l2.lock().unwrap() = None;
                return Resp::Lost;
            }
            ok(json!({"ok": true, "result": {"message_id": id, "chat": {"id": chat}}}))
        };
        match (r.method.as_str(), rest) {
            ("GET", "getMe") => ok(json!({"ok": true, "result": {"id": 123456, "is_bot": true, "username": "northwind_bot"}})),
            ("GET", "getUpdates") => ok(json!({"ok": true, "result": [
                {"update_id": 1, "my_chat_member": {"chat": {"id": -100123, "title": "Northwind News", "type": "channel"}}},
                {"update_id": 2, "message": {"text": "hello", "chat": {"id": 7}}},
                {"update_id": 3, "my_chat_member": {"chat": {"id": -999, "title": "Gone chat", "type": "group"}}}]})),
            ("GET", "getChat") => ok(json!({"ok": true, "result": {"id": -100123, "title": "Northwind News", "username": "northwind_news"}})),
            ("GET", "getChatMemberCount") => ok(json!({"ok": true, "result": 4321})),
            ("POST", "sendMessage") => {
                let b = r.json();
                if r.header("content-type") != "application/json" {
                    return status(400, json!({"ok": false, "error_code": 400, "description": "Bad Request: not json"}));
                }
                message(b["chat_id"].as_str().unwrap_or_default(), json!({"text": b["text"], "parse_mode": b["parse_mode"], "reply_to": b["reply_parameters"]["message_id"]}))
            }
            ("POST", m @ ("sendPhoto" | "sendVideo" | "sendDocument")) => {
                let field = m.trim_start_matches("send").to_lowercase();
                let Some(file) = r.part(&field) else { return status(400, json!({"ok": false, "error_code": 400, "description": "Bad Request: there is no media in the request"})) };
                let chat = r.part("chat_id").map(|p| p.text()).unwrap_or_default();
                message(&chat, json!({"text": r.part("caption").map(|p| p.text()), "file": file.text().len(), "bytes": String::from_utf8_lossy(&file.content), "filename": file.filename, "type": file.kind, "via": m}))
            }
            ("POST", "sendMediaGroup") => {
                let media: Value = serde_json::from_str(&r.part("media").expect("a media part").text()).unwrap();
                let chat = r.part("chat_id").map(|p| p.text()).unwrap_or_default();
                let mut ids = vec![];
                for (i, m) in media.as_array().unwrap().iter().enumerate() {
                    let file = r.part(&format!("f{i}")).expect("every item names a part");
                    assert_eq!(m["media"], format!("attach://f{i}"));
                    assert_eq!(file.content, PNG);
                    let id = 100 + sent.len() as i64;
                    sent.push(json!({"message_id": id, "chat": chat, "text": m["caption"], "via": "group", "type": m["type"]}));
                    ids.push(json!({"message_id": id, "chat": {"id": chat}}));
                }
                ok(json!({"ok": true, "result": ids}))
            }
            ("POST", "deleteMessages") => {
                let b = r.json();
                let ids: Vec<i64> = b["message_ids"].as_array().unwrap().iter().map(|v| v.as_i64().expect("integers")).collect();
                sent.retain(|m| !(b["chat_id"] == m["chat"] && ids.contains(&m["message_id"].as_i64().unwrap())));
                ok(json!({"ok": true, "result": true}))
            }
            _ => status(404, json!({"ok": false, "error_code": 404, "description": "Not Found"})),
        }
    })
    .await;
    let conn = t.connect("telegram_north", "telegram", &[("https://api.telegram.org", &net.base)], json!({"bot_token": TG_TOKEN}), |_| {}).await;
    // Connecting: the chats the bot was added to are what the sign-in reaches.
    let news = t.account("Northwind News", "northwind_news", conn, "-100123").await;
    let rules = t.rules(news).await;
    assert_eq!((rules["name"].as_str(), rules["text"]["format"].as_str(), rules["text"]["max"].as_u64()), (Some("Telegram"), Some("html"), Some(4096)));
    assert!(net.seen().iter().all(|r| r.path().starts_with(&format!("/bot{TG_TOKEN}/"))), "the token is in the path, as Telegram wants it, colon and all");

    // A text post: HTML, the link after the words, to the chat.
    let p = t.post("<b>Spring</b> is here", vec![target(news)], json!({"link": "https://northwind.example/spring"})).await;
    let publication = t.out(p, news).await;
    assert_eq!(publication["external_id"], "-100123:100", "the chat and the message, which is what deleting needs");
    {
        let m = sent.lock().unwrap();
        assert_eq!((m[0]["text"].as_str(), m[0]["parse_mode"].as_str()), (Some("<b>Spring</b> is here https://northwind.example/spring"), Some("HTML")));
        assert_eq!(m[0]["chat"], "-100123");
    }
    assert_eq!(net.to("POST", "sendMessage").len(), 1);

    // Two pictures: one album, each file a part its item names, the words as the first one's caption, none on the second.
    net.clear();
    let p = t.post("Two views", vec![target_with(news, "media", json!({}))], json!({"media": [t.media(&t.png, "a"), t.media(&t.png, "b")]})).await;
    let pics = t.out(p, news).await;
    assert_eq!(pics["external_id"], "-100123:101,102");
    let groups = net.to("POST", "sendMediaGroup");
    assert_eq!(groups.len(), 1, "one album: {:?}", net.order());
    assert!(groups[0].header("content-type").starts_with("multipart/form-data"));
    let media: Value = serde_json::from_str(&groups[0].part("media").unwrap().text()).unwrap();
    assert_eq!(
        media,
        json!([{"type": "photo", "media": "attach://f0", "caption": "Two views", "parse_mode": "HTML"}, {"type": "photo", "media": "attach://f1"}])
    );
    assert_eq!(groups[0].part("chat_id").unwrap().text(), "-100123");

    // A video, then a follow-up that answers the first message.
    net.clear();
    let p = t
        .post(
            "Clip",
            vec![target_with(news, "media", json!({}))],
            json!({"media": [json!({"item": 1, "file": t.mp4["url"]})], "items": [{"text": "More soon"}]}),
        )
        .await;
    let clip = t.out(p, news).await;
    assert_eq!(net.to("POST", "sendVideo").len(), 1);
    let reply = net.to("POST", "sendMessage")[0].json();
    assert_eq!(
        (reply["text"].as_str(), reply["reply_parameters"]["message_id"].as_i64()),
        (Some("More soon"), Some(103)),
        "answering the message before it: {reply}"
    );
    assert_eq!(clip["sent_items"].as_array().unwrap().len(), 2);

    // A refusal, in the words Telegram gives.
    let gone = t.account("Gone chat", "gone", conn, "-999").await;
    let p = t.post("Anyone there?", vec![target(gone)], json!({})).await;
    t.upkeep().await;
    let post = t.get("SocialPost", p).await;
    assert_eq!(post["status"], "Failed");
    assert!(post["failure"].as_str().unwrap().contains("Bad Request: chat not found"), "{post:?}");

    // A lost answer: the message may exist, so it is not sent again and the call says so.
    *lose_next.lock().unwrap() = Some("Lost one".into());
    net.clear();
    let p = t.post("Lost one", vec![target(news)], json!({})).await;
    t.upkeep().await;
    assert_eq!(net.to("POST", "sendMessage").len(), 1, "one try; its answer never came; no second send");
    assert_eq!(sent.lock().unwrap().iter().filter(|m| m["text"] == "Lost one").count(), 1);
    let post = t.get("SocialPost", p).await;
    assert_eq!(post["status"], "Failed");
    assert!(post["failure"].as_str().unwrap().contains("may have been sent"), "{post:?}");

    // Delete: every message the item made, in one call.
    net.clear();
    t.delete_remote(&pics).await;
    let del = net.to("POST", "deleteMessages")[0].json();
    assert_eq!(del, json!({"chat_id": "-100123", "message_ids": [101, 102]}));

    // Numbers: the members, and the chat's name.
    net.clear();
    let checked = t.act(&t.manager, "SocialAccount", news, "check", Value::Null).await.unwrap();
    assert_eq!(checked["read"]["display_name"], "Northwind News", "{checked}");
}

// ───────────── Discord ─────────────

const DC_TOKEN: &str = "MTA.bot.token";

async fn discord(t: &T) {
    // REST v10 (discord.com/developers/docs): `Authorization: Bot <token>`, a User-Agent, JSON or multipart (a
    // `payload_json` part and `files[n]`), a `nonce` with `enforce_nonce` to make a message once, a thread of a message
    // that has the message's own id.
    let messages: Arc<Mutex<Vec<Value>>> = Arc::default();
    let threads: Arc<Mutex<Vec<String>>> = Arc::default();
    let lose: Arc<Mutex<Option<String>>> = Arc::default();
    let (m2, th2, l2) = (messages.clone(), threads.clone(), lose.clone());
    let net = fake(move |r| {
        if r.header("authorization") != format!("Bot {DC_TOKEN}") || !r.header("user-agent").starts_with("DiscordBot (") {
            return status(401, json!({"message": "401: Unauthorized", "code": 0}));
        }
        let Some(path) = r.path().strip_prefix("/api/v10") else { return status(404, json!({"message": "404: Not Found", "code": 0})) };
        let seg: Vec<&str> = path.trim_matches('/').split('/').collect();
        let mut messages = m2.lock().unwrap();
        match (r.method.as_str(), seg.as_slice()) {
            ("GET", ["users", "@me"]) => ok(json!({"id": "B1", "username": "northwind-bot", "bot": true})),
            ("GET", ["users", "@me", "guilds"]) => {
                ok(json!([{"id": "G1", "name": "Northwind HQ", "icon": "abc123"}, {"id": "G2", "name": "Elsewhere", "icon": null}]))
            }
            ("GET", ["guilds", "G1"]) => ok(json!({"id": "G1", "name": "Northwind HQ", "approximate_member_count": 250})),
            ("GET", ["guilds", "G1", "channels"]) => ok(json!([
                {"id": "C0", "type": 4, "name": "Info"}, {"id": "C1", "type": 0, "name": "announcements", "parent_id": "C0"},
                {"id": "C2", "type": 2, "name": "Voice"}, {"id": "C3", "type": 5, "name": "news"}])),
            ("GET", ["guilds", "G1", "members", "search"]) => {
                assert_eq!(r.query().get("query").map(String::as_str), Some("an"));
                ok(json!([{"user": {"id": "U9", "username": "ana", "global_name": "Ana Lima"}, "nick": null}]))
            }
            ("GET", ["channels", id]) => {
                if th2.lock().unwrap().iter().any(|x| x == id) {
                    ok(json!({"id": id, "type": 11}))
                } else {
                    status(404, json!({"message": "Unknown Channel", "code": 10003}))
                }
            }
            ("POST", ["channels", c, "messages", m, "threads"]) => {
                let mut th = th2.lock().unwrap();
                if th.iter().any(|x| x == m) {
                    return status(400, json!({"message": "A thread has already been created for this message", "code": 160004}));
                }
                assert!(messages.iter().any(|x| x["id"] == *m && x["channel_id"] == *c), "a thread is made from a message that is there");
                assert_eq!(r.json()["auto_archive_duration"], 1440);
                th.push(m.to_string());
                ok(json!({"id": m, "type": 11}))
            }
            ("POST", ["channels", c, "messages"]) => {
                let allowed = ["C1", "C2"].contains(c) || th2.lock().unwrap().iter().any(|x| x == c);
                if !allowed {
                    return status(403, json!({"message": "Missing Permissions", "code": 50013}));
                }
                let (body, files) = if r.header("content-type").starts_with("multipart/form-data") {
                    let payload: Value = serde_json::from_str(&r.part("payload_json").expect("payload_json").text()).unwrap();
                    let files: Vec<Value> = (0..10)
                        .filter_map(|i| r.part(&format!("files[{i}]")))
                        .map(|p| json!({"filename": p.filename, "type": p.kind, "same": p.content == PNG}))
                        .collect();
                    (payload, files)
                } else {
                    assert_eq!(r.header("content-type"), "application/json");
                    (r.json(), vec![])
                };
                let nonce = body["nonce"].as_str().unwrap_or_default().to_string();
                assert!(!nonce.is_empty() && nonce.len() <= 25 && body["enforce_nonce"] == true, "{body}");
                if let Some(old) = messages.iter().find(|x| x["nonce"] == nonce.as_str() && x["channel_id"] == *c) {
                    return ok(old.clone());
                }
                let id = format!("M{}", messages.len() + 1);
                let msg = json!({"id": id, "channel_id": c, "content": body["content"], "nonce": nonce, "attachments": body["attachments"], "files": files,
                                 "reference": body["message_reference"]["message_id"], "mentions": body["allowed_mentions"]});
                messages.push(msg.clone());
                if l2.lock().unwrap().as_deref() == body["content"].as_str() {
                    *l2.lock().unwrap() = None;
                    return Resp::Lost;
                }
                ok(msg)
            }
            ("DELETE", ["channels", c, "messages", m]) => {
                messages.retain(|x| !(x["id"] == *m && x["channel_id"] == *c));
                Resp::Answer(204, vec![], String::new())
            }
            _ => status(404, json!({"message": "404: Not Found", "code": 0})),
        }
    })
    .await;
    let conn = t.connect("discord_north", "discord", &[("https://discord.com", &net.base)], json!({"bot_token": DC_TOKEN}), |_| {}).await;
    // Connecting: the servers the bot is in; the server's channels are the choices (text and announcement ones only).
    let hq = t.account("Northwind Discord", "northwind", conn, "G1").await;
    let rules = t.rules(hq).await;
    assert_eq!((rules["name"].as_str(), rules["text"]["format"].as_str(), rules["text"]["max"].as_u64()), (Some("Discord"), Some("markdown"), Some(2000)));
    let reached = t.act(&t.manager, "SocialAccount", hq, "reachable", Value::Null).await.unwrap();
    assert_eq!(reached["accounts"][0]["picture"], "https://cdn.discordapp.com/icons/G1/abc123.png");
    assert_eq!(reached["accounts"][1]["picture"], Value::Null);
    let channels = t.act(&t.author, "SocialAccount", hq, "choices", json!({"setting": "channel"})).await.unwrap();
    assert_eq!(channels["choices"], json!([{"value": "C1", "label": "announcements"}, {"value": "C3", "label": "news"}]), "no category and no voice channel");
    let found = t.act(&t.author, "SocialAccount", hq, "mentions", json!({"query": "an"})).await.unwrap();
    assert_eq!(found["mentions"][0]["text"], "<@U9>");
    let on = |channel: &str| target_with(hq, "message", json!({"channel": channel}));
    let e = t.refused("No channel", vec![target(hq)], json!({})).await;
    assert!(e.contains("Channel is needed"), "{e}");

    // A text post: markdown as it is, the link after the words, one message once (the nonce).
    let p = t.post("**Spring** is here", vec![on("C1")], json!({"link": "https://northwind.example/spring"})).await;
    let first = t.out(p, hq).await;
    assert_eq!(first["external_id"], "C1:M1");
    {
        let m = messages.lock().unwrap();
        assert_eq!(m[0]["content"], "**Spring** is here https://northwind.example/spring");
        assert_eq!(m[0]["mentions"], json!({"parse": ["users"]}), "never @everyone");
    }

    // Pictures: one request, a payload_json and a files[n] part for each, the description of each.
    net.clear();
    let p = t.post("Two views", vec![on("C1")], json!({"media": [t.media(&t.png, "front"), t.media(&t.png, "back")]})).await;
    let pics = t.out(p, hq).await;
    let sends: Vec<Req> = net.to("POST", "/messages");
    assert_eq!(sends.len(), 1, "both files in the one message: {:?}", net.order());
    assert!(sends[0].part("files[0]").unwrap().content == PNG && sends[0].part("files[1]").unwrap().content == PNG);
    let payload: Value = serde_json::from_str(&sends[0].part("payload_json").unwrap().text()).unwrap();
    assert_eq!(payload["attachments"], json!([{"id": 0, "description": "front"}, {"id": 1, "description": "back"}]));
    assert_eq!(payload["content"], "Two views");
    assert_eq!(pics["external_id"], "C1:M2");

    // Replies as a thread of the first message: made once, then each answer posted in it.
    net.clear();
    let p = t.post("Launch", vec![on("C1")], json!({"items": [{"text": "Details"}, {"text": "More"}]})).await;
    let threaded = t.out(p, hq).await;
    let m = messages.lock().unwrap().clone();
    let root = m.iter().find(|x| x["content"] == "Launch").unwrap()["id"].as_str().unwrap().to_string();
    assert_eq!(net.to("POST", "/threads").len(), 1, "one thread: {:?}", net.order());
    let in_thread: Vec<&Value> = m.iter().filter(|x| x["channel_id"] == root.as_str()).collect();
    assert_eq!(in_thread.iter().map(|x| x["content"].as_str().unwrap()).collect::<Vec<_>>(), ["Details", "More"]);
    assert_eq!(threaded["sent_items"].as_array().unwrap().len(), 3);

    // A lost answer: the message was made, and sent again under the same nonce it is the same message.
    *lose.lock().unwrap() = Some("Lost one".into());
    net.clear();
    let p = t.post("Lost one", vec![on("C1")], json!({})).await;
    let kept = t.out(p, hq).await;
    assert!(kept["sent_at"].is_string(), "{kept:?}");
    assert_eq!(messages.lock().unwrap().iter().filter(|x| x["content"] == "Lost one").count(), 1, "one message");
    let tries = net.to("POST", "/messages");
    assert_eq!(tries.len(), 2, "sent again after the answer was lost");
    assert_eq!(tries[0].json()["nonce"], tries[1].json()["nonce"]);

    // A refusal, in Discord's words.
    let p = t.post("Not here", vec![on("C3")], json!({})).await;
    t.upkeep().await;
    let post = t.get("SocialPost", p).await;
    assert!(post["failure"].as_str().unwrap().contains("Missing Permissions"), "{post:?}");

    // A first comment: an answer in the channel to the first message.
    let p = t.post("Question?", vec![on("C1")], json!({"first_comment": "Answer here"})).await;
    t.out(p, hq).await;
    let m = messages.lock().unwrap().clone();
    let asked = m.iter().find(|x| x["content"] == "Question?").unwrap();
    let answer = m.iter().find(|x| x["content"] == "Answer here").unwrap();
    assert_eq!((answer["channel_id"].clone(), answer["reference"].clone()), (asked["channel_id"].clone(), asked["id"].clone()));

    // Delete: by channel and message.
    net.clear();
    t.delete_remote(&first).await;
    assert_eq!(net.order(), ["DELETE /api/v10/channels/C1/messages/M1"]);
    let checked = t.act(&t.manager, "SocialAccount", hq, "check", Value::Null).await.unwrap();
    assert_eq!(checked["read"]["display_name"], "Northwind HQ", "{checked}");
    let n = t.rows("SocialMetric", json!({})).await;
    let _ = n;
}

// ───────────── Slack ─────────────

async fn slack(t: &T) {
    // Web API (api.slack.com/methods): always 200 with `ok`, a bearer token, OAuth v2, uploads
    // by the external-upload flow (a slot, the bytes, the completion), a message's `metadata` read back by
    // conversations.history.
    let messages: Arc<Mutex<Vec<Value>>> = Arc::default();
    let files: Arc<Mutex<HashMap<String, Value>>> = Arc::default();
    let lose: Arc<Mutex<Option<String>>> = Arc::default();
    let (m2, f2, l2) = (messages.clone(), files.clone(), lose.clone());
    let base: Arc<Mutex<String>> = Arc::default();
    let b2 = base.clone();
    let net = fake(move |r| {
        let no = |e: &str| ok(json!({"ok": false, "error": e}));
        let mut messages = m2.lock().unwrap();
        let mut files = f2.lock().unwrap();
        if r.path() == "/api/oauth.v2.access" {
            let f = r.form();
            if f.get("code").map(String::as_str) != Some("CODE-north") || f.get("client_secret").map(String::as_str) != Some("slack-client-secret") || !f.contains_key("client_id") {
                return no("invalid_code");
            }
            return ok(json!({"ok": true, "access_token": "xoxb-1", "token_type": "bot", "scope": "chat:write", "bot_user_id": "UB",
                             "team": {"id": "T1", "name": "Northwind"}, "authed_user": {"id": "U1"}}));
        }
        if let Some(id) = r.path().strip_prefix("/upload/") {
            assert!(r.header("authorization").is_empty(), "the upload address is signed already: no credentials");
            assert_eq!(r.body, PNG, "the bytes are the body");
            files.get_mut(id).expect("a slot").as_object_mut().unwrap().insert("bytes".into(), json!(r.body.len()));
            return Resp::Answer(200, vec![], format!("OK - {}", r.body.len()));
        }
        if r.header("authorization") != "Bearer xoxb-1" {
            return no("invalid_auth");
        }
        let q = r.query();
        match (r.method.as_str(), r.path()) {
            ("GET", "/api/auth.test") => ok(json!({"ok": true, "team_id": "T1", "team": "Northwind", "user": "northwind_bot"})),
            ("GET", "/api/conversations.list") => ok(json!({"ok": true, "channels": [{"id": "C1", "name": "general", "is_member": true}, {"id": "C2", "name": "launches"}]})),
            ("GET", "/api/users.list") => ok(json!({"ok": true, "members": [
                {"id": "U9", "name": "ana", "real_name": "Ana Lima", "deleted": false}, {"id": "U8", "name": "bot", "real_name": "Robot", "is_bot": true, "deleted": false}]})),
            ("GET", "/api/files.getUploadURLExternal") => {
                let id = format!("F{}", files.len() + 1);
                files.insert(id.clone(), json!({"name": q.get("filename"), "length": q.get("length")}));
                ok(json!({"ok": true, "upload_url": format!("{}/upload/{id}", b2.lock().unwrap()), "file_id": id}))
            }
            ("POST", "/api/files.completeUploadExternal") => {
                let b = r.json();
                let id = b["files"][0]["id"].as_str().unwrap().to_string();
                let f = files.get_mut(&id).expect("a slot");
                assert!(f["bytes"].is_number(), "the bytes came before the completion");
                f.as_object_mut().unwrap().insert("title".into(), b["files"][0]["title"].clone());
                ok(json!({"ok": true, "files": [{"id": id, "title": b["files"][0]["title"]}]}))
            }
            ("GET", "/api/files.info") => match files.get(q.get("file").map(String::as_str).unwrap_or_default()) {
                Some(f) if f["title"].is_string() => ok(json!({"ok": true, "file": {"id": q["file"], "title": f["title"]}})),
                _ => no("file_not_found"),
            },
            ("POST", "/api/chat.postMessage") => {
                assert_eq!(r.header("content-type"), "application/json");
                let b = r.json();
                if !["C1", "C2"].contains(&b["channel"].as_str().unwrap_or_default()) {
                    return no("channel_not_found");
                }
                let ts = format!("17000000{:02}.000100", messages.len() + 10);
                let m = json!({"channel": b["channel"], "ts": ts, "text": b["text"], "thread_ts": b["thread_ts"], "blocks": b["blocks"], "metadata": b["metadata"]});
                messages.push(m);
                if l2.lock().unwrap().as_deref() == b["text"].as_str() {
                    *l2.lock().unwrap() = None;
                    return Resp::Lost;
                }
                ok(json!({"ok": true, "channel": b["channel"], "ts": ts}))
            }
            ("GET", "/api/conversations.history") => {
                assert_eq!(q.get("include_all_metadata").map(String::as_str), Some("true"));
                let mine: Vec<Value> = messages.iter().filter(|m| m["channel"] == q["channel"].as_str()).rev().cloned().collect();
                ok(json!({"ok": true, "messages": mine}))
            }
            ("GET", "/api/chat.getPermalink") => ok(json!({"ok": true, "permalink": format!("https://northwind.slack.test/archives/{}/p{}", q["channel"], q["message_ts"].replace('.', ""))})),
            ("POST", "/api/chat.delete") => {
                let b = r.json();
                let before = messages.len();
                messages.retain(|m| !(m["channel"] == b["channel"] && m["ts"] == b["ts"]));
                if messages.len() == before { no("message_not_found") } else { ok(json!({"ok": true})) }
            }
            _ => no("unknown_method"),
        }
    })
    .await;
    *base.lock().unwrap() = net.base.clone();
    let conn = t
        .connect(
            "slack_north",
            "slack",
            &[("https://slack.com", &net.base), ("https://files.slack.com", &net.base)],
            json!({"client_secret": "slack-client-secret"}),
            |d| {
                d["auth"]["provider"]["client_id"] = json!("slack-client-id");
            },
        )
        .await;
    // Connecting: the browser is sent to the authorize address with the scopes, the code is exchanged
    // for the bot token, the workspace is the account.
    let sent_to = t.sign_in(conn, "CODE-north").await;
    let q: HashMap<String, String> = sent_to.query_pairs().into_owned().collect();
    assert_eq!(sent_to.path(), "/oauth/v2/authorize");
    // (round five) Slack's scopes joined by commas (scope_separator, BD-72).
    assert!(q["scope"].starts_with("chat:write,chat:write.public,channels:read") && q["client_id"] == "slack-client-id", "{sent_to}");
    let ws = t.account("Northwind Slack", "northwind_bot", conn, "T1").await;
    let rules = t.rules(ws).await;
    assert_eq!((rules["name"].as_str(), rules["text"]["max"].as_u64(), rules["settings"][0]["key"].as_str()), (Some("Slack"), Some(4000), Some("channel")));
    let channels = t.act(&t.author, "SocialAccount", ws, "choices", json!({"setting": "channel"})).await.unwrap();
    assert_eq!(channels["choices"], json!([{"value": "C1", "label": "general"}, {"value": "C2", "label": "launches"}]));
    let found = t.act(&t.author, "SocialAccount", ws, "mentions", json!({"query": "ana"})).await.unwrap();
    assert_eq!(found["mentions"], json!([{"value": "U9", "label": "Ana Lima", "picture": null, "text": "<@U9>"}]));
    let on = |kind: &str, channel: &str| target_with(ws, kind, json!({"channel": channel}));

    // A text post with a threaded follow-up, a permalink.
    let p = t
        .post("Spring is here", vec![on("message", "C1")], json!({"link": "https://northwind.example/spring", "items": [{"text": "More in the thread"}]}))
        .await;
    let first = t.out(p, ws).await;
    let (head, reply) = {
        let m = messages.lock().unwrap();
        (m[0].clone(), m[1].clone())
    };
    assert_eq!(first["external_id"], format!("C1:{}", head["ts"].as_str().unwrap()));
    assert_eq!((head["text"].as_str(), head["blocks"].is_null()), (Some("Spring is here https://northwind.example/spring"), true));
    assert!(head["metadata"]["event_payload"]["ref"].as_str().unwrap().starts_with("publish:"), "the call's key, to read it back by");
    assert_eq!((reply["text"].as_str(), reply["thread_ts"].clone()), (Some("More in the thread"), head["ts"].clone()), "in the thread of the first");
    assert!(first["permalink"].as_str().unwrap().starts_with("https://northwind.slack.test/archives/C1/p"), "{first:?}");

    // Pictures: for each, a slot, the bytes, the completion (in that order), then image blocks that name the files.
    net.clear();
    let p = t.post("Two views", vec![on("images", "C2")], json!({"media": [t.media(&t.png, "front"), t.media(&t.png, "back")]})).await;
    let pics = t.out(p, ws).await;
    let order: Vec<String> = net.order().into_iter().filter(|o| !o.contains("getPermalink") && !o.contains("auth.test")).collect();
    assert_eq!(
        order,
        [
            "GET /api/files.getUploadURLExternal",
            "POST /upload/F1",
            "POST /api/files.completeUploadExternal",
            "GET /api/files.getUploadURLExternal",
            "POST /upload/F2",
            "POST /api/files.completeUploadExternal",
            "POST /api/chat.postMessage"
        ]
    );
    let q = net.to("GET", "getUploadURLExternal")[0].query();
    assert_eq!((q["filename"].as_str(), q["length"].parse::<usize>().unwrap()), ("cat.png", PNG.len()));
    let blocks = messages.lock().unwrap().last().unwrap()["blocks"].clone();
    assert_eq!(blocks[0]["text"]["text"], "Two views");
    assert_eq!(
        (blocks[1]["slack_file"]["id"].clone(), blocks[1]["alt_text"].clone(), blocks[2]["slack_file"]["id"].clone(), blocks[2]["alt_text"].clone()),
        (json!("F1"), json!("front"), json!("F2"), json!("back"))
    );

    // A lost answer: the message exists; the call reads it back by the key in its metadata and does not send again.
    *lose.lock().unwrap() = Some("Lost one".into());
    net.clear();
    let p = t.post("Lost one", vec![on("message", "C1")], json!({})).await;
    let kept = t.out(p, ws).await;
    assert!(kept["sent_at"].is_string(), "{kept:?}");
    assert_eq!(net.to("POST", "chat.postMessage").len(), 1, "sent once");
    assert_eq!(net.to("GET", "conversations.history").len(), 1, "and read back");
    assert_eq!(messages.lock().unwrap().iter().filter(|m| m["text"] == "Lost one").count(), 1);
    assert_eq!(kept["external_id"].as_str().unwrap().split(':').next(), Some("C1"));

    // A refusal: Slack answers 200 with ok false. The call fails, once (the words are the platform's limit; see the notes).
    net.clear();
    let p = t.post("Nowhere", vec![on("message", "C9")], json!({})).await;
    t.upkeep().await;
    let post = t.get("SocialPost", p).await;
    assert_eq!(post["status"], "Failed", "{post:?}");
    assert_eq!(net.to("POST", "chat.postMessage").len(), 1, "a refusal is not sent again");

    // Delete: by channel and timestamp.
    net.clear();
    t.delete_remote(&pics).await;
    let del = net.to("POST", "chat.delete")[0].json();
    assert_eq!(del["channel"], "C2");
    assert!(!messages.lock().unwrap().iter().any(|m| m["text"] == "Two views"));
    let checked = t.act(&t.manager, "SocialAccount", ws, "check", Value::Null).await.unwrap();
    assert_eq!(checked["read"]["display_name"], "Northwind", "{checked}");
}

// ───────────── WordPress ─────────────

async fn wordpress(t: &T) {
    // REST API (developer.wordpress.org/rest-api): basic auth with an application password, /types, /categories, /tags,
    // /media (the bytes as the body, the name in Content-Disposition), /posts (title, html content, status, term ids,
    // featured_media), `context=edit` for the raw title.
    let posts: Arc<Mutex<Vec<Value>>> = Arc::default();
    let media: Arc<Mutex<Vec<Value>>> = Arc::default();
    let lose: Arc<Mutex<Option<String>>> = Arc::default();
    let base: Arc<Mutex<String>> = Arc::default();
    let (p2, m2, l2, b2) = (posts.clone(), media.clone(), lose.clone(), base.clone());
    let net = fake(move |r| {
        let want = format!("Basic {}", b64(b"editor:abcd efgh ijkl mnop"));
        let err = |code: u16, c: &str, m: &str| status(code, json!({"code": c, "message": m, "data": {"status": code}}));
        if r.header("authorization") != want {
            return err(401, "rest_not_logged_in", "You are not currently logged in.");
        }
        let site = b2.lock().unwrap().clone();
        let mut posts = p2.lock().unwrap();
        let mut media = m2.lock().unwrap();
        let q = r.query();
        let path = r.path().trim_start_matches("/wp-json").to_string();
        match (r.method.as_str(), path.as_str()) {
            ("GET", "/") => ok(json!({"name": "Northwind Blog", "url": site, "home": site})),
            ("GET", "/wp/v2/types") => ok(json!({
                "post": {"name": "Posts", "rest_base": "posts"}, "page": {"name": "Pages", "rest_base": "pages"},
                "attachment": {"name": "Media", "rest_base": "media"}, "wp_block": {"name": "Patterns", "rest_base": "blocks"}})),
            ("GET", "/wp/v2/categories") => ok(json!([{"id": 3, "name": "News"}, {"id": 4, "name": "Launches"}])),
            ("GET", "/wp/v2/tags") => {
                assert_eq!(q.get("search").map(String::as_str), Some("sp"));
                ok(json!([{"id": 7, "name": "spring"}]))
            }
            ("POST", "/wp/v2/media") => {
                let name = r.header("content-disposition").to_string();
                assert!(name.starts_with("attachment; filename=\"cat.png\""), "{name}");
                assert_eq!((r.header("content-type"), r.body.as_slice()), ("image/png", PNG));
                let id = 50 + media.len() as i64;
                media.push(json!({"id": id, "alt": null}));
                Resp::Answer(201, vec![], json!({"id": id, "source_url": format!("{site}/wp-content/cat.png")}).to_string())
            }
            ("POST", m) if m.starts_with("/wp/v2/media/") => {
                let id: i64 = m.rsplit('/').next().unwrap().parse().unwrap();
                media.iter_mut().find(|x| x["id"] == id).expect("a medium")["alt"] = r.json()["alt_text"].clone();
                ok(json!({"id": id}))
            }
            ("POST", p @ ("/wp/v2/posts" | "/wp/v2/pages")) => {
                let b = r.json();
                if b["title"] == "Forbidden" {
                    return err(401, "rest_cannot_create", "Sorry, you are not allowed to create posts as this user.");
                }
                let id = 100 + posts.len() as i64;
                let post = json!({"id": id, "type": p, "title": {"raw": b["title"]}, "content": b["content"], "status": b["status"], "categories": b["categories"], "tags": b["tags"],
                                  "featured_media": b["featured_media"], "slug": b["slug"], "link": format!("{site}/?p={id}"), "date": Utc::now().to_rfc3339()});
                posts.push(post);
                if l2.lock().unwrap().as_deref() == b["title"].as_str() {
                    *l2.lock().unwrap() = None;
                    return Resp::Lost;
                }
                Resp::Answer(201, vec![], json!({"id": id, "link": format!("{site}/?p={id}")}).to_string())
            }
            // (social-2) The upkeep asks for a post's numbers: the comments' total from the header.
            ("GET", "/wp/v2/comments") => with_headers(200, &[("X-WP-Total", "3")], "[]"),
            ("GET", "/wp/v2/posts") => {
                assert_eq!((q.get("status").map(String::as_str), q.get("context").map(String::as_str)), (Some("any"), Some("edit")));
                assert!(q.contains_key("after"));
                let found: Vec<Value> = posts.iter().filter(|x| x["title"]["raw"] == q["search"].as_str()).cloned().collect();
                ok(Value::Array(found))
            }
            ("DELETE", d) if d.starts_with("/wp/v2/posts/") => {
                let id: i64 = d.rsplit('/').next().unwrap().parse().unwrap();
                posts.retain(|x| x["id"] != id);
                ok(json!({"id": id, "deleted": false}))
            }
            _ => err(404, "rest_no_route", "No route was found matching the URL and request method."),
        }
    })
    .await;
    *base.lock().unwrap() = net.base.clone();
    let conn = t
        .connect("wordpress_north", "wordpress", &[("https://wordpress.example", &net.base)], json!({"application_password": "abcd efgh ijkl mnop"}), |d| {
            d["auth"]["username"] = json!("editor");
        })
        .await;
    let blog = t.account("Northwind Blog", "blog", conn, &net.base).await;
    let rules = t.rules(blog).await;
    assert_eq!((rules["name"].as_str(), rules["text"]["format"].as_str()), (Some("WordPress"), Some("html")));
    let types = t.act(&t.author, "SocialAccount", blog, "choices", json!({"setting": "post_type"})).await.unwrap();
    let mut kinds = types["choices"].as_array().unwrap().clone();
    kinds.sort_by_key(|k| k["value"].to_string());
    assert_eq!(kinds, [json!({"value": "pages", "label": "Pages"}), json!({"value": "posts", "label": "Posts"})], "no media, no patterns");
    let cats = t.act(&t.author, "SocialAccount", blog, "choices", json!({"setting": "categories"})).await.unwrap();
    assert_eq!(cats["choices"], json!([{"value": "3", "label": "News"}, {"value": "4", "label": "Launches"}]));
    let tags = t.act(&t.author, "SocialAccount", blog, "choices", json!({"setting": "tags", "query": "sp"})).await.unwrap();
    assert_eq!(tags["choices"], json!([{"value": "7", "label": "spring"}]));
    let article = |settings: Value| target_with(blog, "article", settings);
    let e = t.refused("<p>No title</p>", vec![article(json!({}))], json!({})).await;
    assert!(e.contains("needs a title"), "{e}");

    // An article with a cover picture: the picture first (its bytes as the body, then its description), then the post.
    net.clear();
    let p = t
        .post(
            "<p>Spring is here</p>",
            vec![article(json!({"title": "Spring", "status": "draft", "categories": ["3"], "tags": ["7"], "slug": "spring-2027"}))],
            json!({"media": [t.media(&t.png, "A cat in bloom")]}),
        )
        .await;
    let out = t.out(p, blog).await;
    assert_eq!(out["external_id"], "posts:100");
    assert_eq!(out["permalink"], format!("{}/?p=100", net.base));
    assert_eq!(
        net.order().into_iter().filter(|o| o != "GET /wp-json/").collect::<Vec<_>>(),
        ["POST /wp-json/wp/v2/media", "POST /wp-json/wp/v2/media/50", "POST /wp-json/wp/v2/posts", "GET /wp-json/wp/v2/comments"]
    );
    {
        let m = media.lock().unwrap();
        assert_eq!(m[0]["alt"], "A cat in bloom");
        let post = posts.lock().unwrap()[0].clone();
        assert_eq!(
            (post["title"]["raw"].as_str(), post["content"].as_str(), post["status"].as_str(), post["featured_media"].as_i64(), post["slug"].as_str()),
            (Some("Spring"), Some("<p>Spring is here</p>"), Some("draft"), Some(50), Some("spring-2027"))
        );
        assert_eq!((post["categories"].clone(), post["tags"].clone()), (json!([3]), json!([7])), "term ids as numbers");
    }

    // A page, by the kind of content the site has.
    let p = t.post("<p>About us</p>", vec![article(json!({"title": "About", "post_type": "pages"}))], json!({})).await;
    let page = t.out(p, blog).await;
    assert_eq!(page["external_id"], "pages:101");
    assert_eq!(posts.lock().unwrap()[1]["type"], "/wp/v2/pages");

    // A lost answer: the post was made; the call finds it by its title since the publication began and does not send again.
    *lose.lock().unwrap() = Some("Lost one".into());
    net.clear();
    let p = t.post("<p>Lost</p>", vec![article(json!({"title": "Lost one"}))], json!({})).await;
    let kept = t.out(p, blog).await;
    assert!(kept["sent_at"].is_string(), "{kept:?}");
    assert_eq!(net.to("POST", "/wp/v2/posts").len(), 1, "sent once");
    assert_eq!(net.to("GET", "/wp/v2/posts").len(), 1, "read back once");
    assert_eq!(posts.lock().unwrap().iter().filter(|x| x["title"]["raw"] == "Lost one").count(), 1);
    assert_eq!(kept["external_id"], "posts:102");

    // A refusal, in WordPress's words.
    let p = t.post("<p>No</p>", vec![article(json!({"title": "Forbidden"}))], json!({})).await;
    t.upkeep().await;
    let post = t.get("SocialPost", p).await;
    assert!(post["failure"].as_str().unwrap().contains("not allowed to create posts as this user"), "{post:?}");

    // Delete: to the trash, by the kind of content and the id.
    net.clear();
    t.delete_remote(&out).await;
    assert_eq!(net.order(), ["DELETE /wp-json/wp/v2/posts/100"]);
    assert!(net.to("DELETE", "posts")[0].target.find("force").is_none(), "the trash, not for good");
    let checked = t.act(&t.manager, "SocialAccount", blog, "check", Value::Null).await.unwrap();
    assert_eq!(checked["read"]["display_name"], "Northwind Blog", "{checked}");
}

// ───────────── Medium ─────────────

async fn medium(t: &T) {
    // API (github.com/Medium/medium-api-docs): an integration token as a bearer, /me, /users/{id}/posts and
    // /publications/{id}/posts with `contentFormat`, `publishStatus`, `tags` (three at most), `canonicalUrl`, /images.
    let articles: Arc<Mutex<Vec<Value>>> = Arc::default();
    let lose: Arc<Mutex<Option<String>>> = Arc::default();
    let (a2, l2) = (articles.clone(), lose.clone());
    let net = fake(move |r| {
        let err = |code: u16, c: i64, m: &str| status(code, json!({"errors": [{"message": m, "code": c}]}));
        if r.header("authorization") != "Bearer medium-token" {
            return err(401, 6003, "Token was invalid.");
        }
        let mut articles = a2.lock().unwrap();
        match (r.method.as_str(), r.path()) {
            ("GET", "/v1/me") => ok(json!({"data": {"id": "u1", "username": "northwind", "name": "Northwind", "imageUrl": "https://miro.medium.test/u1.png"}})),
            ("GET", "/v1/users/u1/publications") => ok(json!({"data": [{"id": "p1", "name": "Northwind Blog"}]})),
            ("POST", "/v1/images") => {
                let f = r.part("image").expect("an image part");
                assert_eq!((f.content.as_slice(), f.kind.as_deref()), (PNG, Some("image/png")));
                ok(json!({"data": {"url": "https://cdn-images-1.medium.test/max/cat.png", "md5": "x"}}))
            }
            ("POST", p @ ("/v1/users/u1/posts" | "/v1/publications/p1/posts")) => {
                let b = r.json();
                if b["title"] == "Forbidden" {
                    return err(403, 2002, "You do not have permission to publish in this publication.");
                }
                assert_eq!(b["contentFormat"], "markdown");
                assert!(b["tags"].as_array().is_none_or(|t| t.len() <= 3));
                let id = format!("a{}", articles.len() + 1);
                articles.push(json!({"id": id, "via": p, "body": b}));
                if l2.lock().unwrap().as_deref() == b["title"].as_str() {
                    *l2.lock().unwrap() = None;
                    return Resp::Lost;
                }
                Resp::Answer(201, vec![], json!({"data": {"id": id, "title": b["title"], "url": format!("https://medium.test/@northwind/{id}"), "publishStatus": b["publishStatus"]}}).to_string())
            }
            _ => err(404, 404, "Not found"),
        }
    })
    .await;
    let conn = t.connect("medium_north", "medium", &[("https://api.medium.com", &net.base)], json!({"integration_token": "medium-token"}), |_| {}).await;
    let me = t.account("Northwind Medium", "northwind", conn, "u1").await;
    let rules = t.rules(me).await;
    assert_eq!((rules["name"].as_str(), rules["text"]["format"].as_str()), (Some("Medium"), Some("markdown")));
    let pubs = t.act(&t.author, "SocialAccount", me, "choices", json!({"setting": "publication"})).await.unwrap();
    assert_eq!(pubs["choices"], json!([{"value": "p1", "label": "Northwind Blog"}]));
    let article = |settings: Value| target_with(me, "article", settings);

    // A story in markdown with a picture on top, tags, the original address and a visibility.
    let p = t
        .post(
            "# Spring\n\nIt is here.",
            vec![article(json!({"title": "Spring", "tags": "spring, launch ,, news", "canonical": "https://northwind.example/spring", "status": "draft"}))],
            json!({"link": "https://northwind.example/spring", "media": [t.media(&t.png, "A cat")]}),
        )
        .await;
    let out = t.out(p, me).await;
    assert_eq!((out["external_id"].as_str(), out["permalink"].as_str()), (Some("a1"), Some("https://medium.test/@northwind/a1")));
    {
        let a = articles.lock().unwrap();
        assert_eq!(a[0]["via"], "/v1/users/u1/posts");
        let b = &a[0]["body"];
        assert_eq!(b["content"], "![A cat](https://cdn-images-1.medium.test/max/cat.png)\n\n# Spring\n\nIt is here. https://northwind.example/spring");
        assert_eq!(
            (b["tags"].clone(), b["canonicalUrl"].as_str(), b["publishStatus"].as_str()),
            (json!(["spring", "launch", "news"]), Some("https://northwind.example/spring"), Some("draft"))
        );
    }
    // In a publication, by the publication's own address.
    let p = t.post("In the blog", vec![article(json!({"title": "Blog", "publication": "p1"}))], json!({})).await;
    t.out(p, me).await;
    assert_eq!(articles.lock().unwrap()[1]["via"], "/v1/publications/p1/posts");

    // A lost answer: nothing can show whether Medium made it (no list of one's stories), so it is not sent again.
    *lose.lock().unwrap() = Some("Lost one".into());
    let p = t.post("Lost", vec![article(json!({"title": "Lost one"}))], json!({})).await;
    t.upkeep().await;
    let post = t.get("SocialPost", p).await;
    assert_eq!(post["status"], "Failed");
    assert!(post["failure"].as_str().unwrap().contains("may have been sent"), "{post:?}");
    assert_eq!(articles.lock().unwrap().iter().filter(|a| a["body"]["title"] == "Lost one").count(), 1, "one story");

    // A refusal, in Medium's words.
    let p = t.post("No", vec![article(json!({"title": "Forbidden"}))], json!({})).await;
    t.upkeep().await;
    let post = t.get("SocialPost", p).await;
    assert!(post["failure"].as_str().unwrap().contains("do not have permission to publish"), "{post:?}");

    // No delete: the API has none.
    let e = t.act(&t.manager, "SocialPublication", uid(&out["id"]), "delete_remote", Value::Null).await.unwrap_err().to_string();
    assert!(e.contains("does not offer to delete"), "{e}");
    let checked = t.act(&t.manager, "SocialAccount", me, "check", Value::Null).await.unwrap();
    assert_eq!(checked["read"]["display_name"], "Northwind", "{checked}");
}

// ───────────── DEV Community ─────────────

async fn devto(t: &T) {
    // Forem API v1 (developers.forem.com/api/v1): an `api-key` header and the v1 Accept type, /users/me, /tags,
    // /articles (an `article` object), /articles/me/all, /organizations/{username}, PUT /articles/{id}.
    let articles: Arc<Mutex<Vec<Value>>> = Arc::default();
    let lose: Arc<Mutex<Option<String>>> = Arc::default();
    let (a2, l2) = (articles.clone(), lose.clone());
    let net = fake(move |r| {
        let err = |code: u16, m: &str| status(code, json!({"error": m, "status": code}));
        if r.header("api-key") != "devto-key" || r.header("accept") != "application/vnd.forem.api-v1+json" {
            return err(401, "unauthorized");
        }
        let mut articles = a2.lock().unwrap();
        match (r.method.as_str(), r.path()) {
            ("GET", "/api/users/me") => ok(json!({"id": 77, "name": "Northwind", "username": "northwind", "profile_image": "https://dev.to/p.png"})),
            ("GET", "/api/tags") => ok(json!([{"id": 1, "name": "webdev"}, {"id": 2, "name": "rust"}])),
            ("GET", "/api/articles/me/all") => {
                let list: Vec<Value> = articles
                    .iter()
                    .rev()
                    .map(|a: &Value| json!({"id": a["id"], "title": a["article"]["title"], "url": a["url"], "published_timestamp": a["at"],
                                            "organization": if a["article"]["organization_id"].is_null() { Value::Null } else { json!({"username": "northwindorg"}) }}))
                    .collect();
                let mut list = list;
                list.push(json!({"id": 1, "title": "Old", "url": "https://dev.to/old", "published_timestamp": "2020-01-01T00:00:00Z", "organization": {"username": "northwindorg"}}));
                list.push(json!({"id": 2, "title": "Older", "url": "https://dev.to/older", "published_timestamp": "2020-01-01T00:00:00Z", "organization": {"username": "northwindorg"}}));
                ok(Value::Array(list))
            }
            ("GET", "/api/organizations/northwindorg") => ok(json!({"id": 4242, "name": "Northwind Org", "username": "northwindorg"})),
            ("POST", "/api/articles") => {
                let b = r.json();
                let a = &b["article"];
                if a["title"] == "Forbidden" {
                    return err(422, "Validation failed: Title has already been taken");
                }
                assert!(a["tags"].as_array().is_none_or(|t| t.len() <= 4));
                let id = 900 + articles.len() as i64;
                articles.push(json!({"id": id, "article": a, "url": format!("https://dev.to/northwind/a-{id}"), "at": Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()}));
                if l2.lock().unwrap().as_deref() == a["title"].as_str() {
                    *l2.lock().unwrap() = None;
                    return Resp::Lost;
                }
                Resp::Answer(201, vec![], json!({"id": id, "url": format!("https://dev.to/northwind/a-{id}")}).to_string())
            }
            ("PUT", p) if p.starts_with("/api/articles/") => {
                let id: i64 = p.rsplit('/').next().unwrap().parse().unwrap();
                let a = articles.iter_mut().find(|a| a["id"] == id).expect("an article");
                a["unpublished"] = json!(r.json()["article"]["published"] == false);
                ok(json!({"id": id}))
            }
            _ => err(404, "not found"),
        }
    })
    .await;
    let conn = t.connect("devto_north", "devto", &[("https://dev.to", &net.base)], json!({"api_key": "devto-key"}), |_| {}).await;
    let me = t.account("Northwind DEV", "northwind", conn, "77").await;
    let rules = t.rules(me).await;
    assert_eq!((rules["name"].as_str(), rules["text"]["format"].as_str()), (Some("DEV Community"), Some("markdown")));
    let tags = t.act(&t.author, "SocialAccount", me, "choices", json!({"setting": "tags"})).await.unwrap();
    assert_eq!(tags["choices"], json!([{"value": "webdev", "label": "webdev"}, {"value": "rust", "label": "rust"}]));
    let orgs = t.act(&t.author, "SocialAccount", me, "choices", json!({"setting": "organization"})).await.unwrap();
    assert_eq!(orgs["choices"], json!([{"value": "4242", "label": "Northwind Org"}]), "each organisation once");
    assert_eq!(net.to("GET", "/organizations/").len(), 1);
    let article = |settings: Value| target_with(me, "article", settings);
    let e = t.refused("Body", vec![article(json!({"title": "T", "tags": ["a", "b", "c", "d", "e"]}))], json!({})).await;
    assert!(e.to_lowercase().contains("tags"), "five tags are one too many: {e}");

    // An article: markdown, tags, cover address, original address, an organisation, published.
    let p = t
        .post(
            "# Spring\n\nIt is here.",
            vec![article(json!({"title": "Spring", "tags": ["rust", "webdev"], "cover": "https://northwind.example/cover.png", "canonical": "https://northwind.example/spring", "organization": "4242"}))],
            json!({"link": "https://northwind.example/spring"}),
        )
        .await;
    let out = t.out(p, me).await;
    assert_eq!((out["external_id"].as_str(), out["permalink"].as_str()), (Some("900"), Some("https://dev.to/northwind/a-900")));
    {
        let a = articles.lock().unwrap()[0]["article"].clone();
        assert_eq!(a["body_markdown"], "# Spring\n\nIt is here. https://northwind.example/spring");
        assert_eq!(
            (a["tags"].clone(), a["main_image"].as_str(), a["canonical_url"].as_str(), a["organization_id"].as_i64(), a["published"].as_bool()),
            (json!(["rust", "webdev"]), Some("https://northwind.example/cover.png"), Some("https://northwind.example/spring"), Some(4242), Some(true))
        );
    }

    // A lost answer: the article was made; the call finds it in the author's own list and does not send again.
    *lose.lock().unwrap() = Some("Lost one".into());
    net.clear();
    let p = t.post("Lost", vec![article(json!({"title": "Lost one"}))], json!({})).await;
    let kept = t.out(p, me).await;
    assert!(kept["sent_at"].is_string(), "{kept:?}");
    assert_eq!(net.to("POST", "/articles").len(), 1, "sent once");
    assert_eq!(articles.lock().unwrap().iter().filter(|a| a["article"]["title"] == "Lost one").count(), 1);
    assert_eq!(kept["external_id"], "901");

    // A refusal, in DEV's words.
    let p = t.post("No", vec![article(json!({"title": "Forbidden"}))], json!({})).await;
    t.upkeep().await;
    let post = t.get("SocialPost", p).await;
    assert!(post["failure"].as_str().unwrap().contains("Title has already been taken"), "{post:?}");

    // "Delete" unpublishes: the API has no delete.
    net.clear();
    t.delete_remote(&out).await;
    assert_eq!(net.order(), ["PUT /api/articles/900"]);
    assert_eq!(articles.lock().unwrap()[0]["unpublished"], true);
    let checked = t.act(&t.manager, "SocialAccount", me, "check", Value::Null).await.unwrap();
    assert_eq!(checked["read"]["display_name"], "Northwind", "{checked}");
}

// ───────────── Hashnode ─────────────

async fn hashnode(t: &T) {
    // GraphQL (apidocs.hashnode.com): one POST address, the personal access token as the Authorization header with no
    // prefix, `me`, `publishPost(input)`, `publication(id).posts`, `removePost`; failures are `errors` in a 200 answer.
    let posts: Arc<Mutex<Vec<Value>>> = Arc::default();
    let lose: Arc<Mutex<Option<String>>> = Arc::default();
    let (p2, l2) = (posts.clone(), lose.clone());
    let net = fake(move |r| {
        if r.header("authorization") != "hn-token" {
            return ok(json!({"errors": [{"message": "You are not authenticated"}], "data": null}));
        }
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/"));
        let b = r.json();
        let q = b["query"].as_str().unwrap_or_default();
        let mut posts = p2.lock().unwrap();
        if q.contains("publishPost") {
            let i = &b["variables"]["input"];
            if i["title"] == "Forbidden" {
                return ok(json!({"errors": [{"message": "You do not have permission to publish to this publication"}], "data": null}));
            }
            let id = format!("hn{}", posts.len() + 1);
            posts.push(json!({"id": id, "input": i, "url": format!("https://northwind.hashnode.dev/{id}"), "at": Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()}));
            if l2.lock().unwrap().as_deref() == i["title"].as_str() {
                *l2.lock().unwrap() = None;
                return Resp::Lost;
            }
            return ok(json!({"data": {"publishPost": {"post": {"id": id, "url": format!("https://northwind.hashnode.dev/{id}")}}}}));
        }
        if q.contains("removePost") {
            let id = b["variables"]["input"]["id"].clone();
            posts.retain(|p| p["id"] != id);
            return ok(json!({"data": {"removePost": {"post": {"id": id}}}}));
        }
        if q.contains("publication(id") {
            assert_eq!(b["variables"]["id"], "pub1");
            let edges: Vec<Value> = posts.iter().rev().map(|p| json!({"node": {"id": p["id"], "url": p["url"], "title": p["input"]["title"], "publishedAt": p["at"]}})).collect();
            return ok(json!({"data": {"publication": {"posts": {"edges": edges}}}}));
        }
        if q.contains("publications(first") {
            return ok(json!({"data": {"me": {"publications": {"edges": [{"node": {"id": "pub1", "title": "Northwind Engineering"}}]}}}}));
        }
        if q.contains("me {") {
            return ok(json!({"data": {"me": {"id": "user1", "username": "northwind", "name": "Northwind", "profilePicture": "https://cdn.hashnode.test/me.png"}}}));
        }
        ok(json!({"errors": [{"message": "unknown query"}]}))
    })
    .await;
    let conn = t.connect("hashnode_north", "hashnode", &[("https://gql.hashnode.com", &net.base)], json!({"access_token": "hn-token"}), |_| {}).await;
    let me = t.account("Northwind Hashnode", "northwind", conn, "user1").await;
    let rules = t.rules(me).await;
    assert_eq!((rules["name"].as_str(), rules["settings"][0]["key"].as_str()), (Some("Hashnode"), Some("publication")));
    let pubs = t.act(&t.author, "SocialAccount", me, "choices", json!({"setting": "publication"})).await.unwrap();
    assert_eq!(pubs["choices"], json!([{"value": "pub1", "label": "Northwind Engineering"}]));
    let article = |settings: Value| target_with(me, "article", settings);
    let e = t.refused("Body", vec![article(json!({"title": "T"}))], json!({})).await;
    assert!(e.contains("Publication is needed"), "{e}");

    let p = t
        .post(
            "# Spring\n\nIt is here.",
            vec![article(json!({"publication": "pub1", "title": "Spring", "subtitle": "At last", "tags": "Rust, web dev,, ", "canonical": "https://northwind.example/spring", "cover": "https://northwind.example/cover.png"}))],
            json!({}),
        )
        .await;
    let out = t.out(p, me).await;
    assert_eq!((out["external_id"].as_str(), out["permalink"].as_str()), (Some("hn1"), Some("https://northwind.hashnode.dev/hn1")));
    {
        let i = posts.lock().unwrap()[0]["input"].clone();
        assert_eq!(
            (i["publicationId"].as_str(), i["contentMarkdown"].as_str(), i["subtitle"].as_str()),
            (Some("pub1"), Some("# Spring\n\nIt is here."), Some("At last"))
        );
        assert_eq!(i["tags"], json!([{"slug": "rust", "name": "Rust"}, {"slug": "web-dev", "name": "web dev"}]));
        assert_eq!(
            (i["originalArticleURL"].as_str(), i["coverImageOptions"]["coverImageURL"].as_str()),
            (Some("https://northwind.example/spring"), Some("https://northwind.example/cover.png"))
        );
    }

    // A lost answer: the post was made; the call finds it in the publication's latest posts and does not send again.
    *lose.lock().unwrap() = Some("Lost one".into());
    net.clear();
    let p = t.post("Lost", vec![article(json!({"publication": "pub1", "title": "Lost one"}))], json!({})).await;
    let kept = t.out(p, me).await;
    assert!(kept["sent_at"].is_string(), "{kept:?}");
    assert_eq!(net.seen().iter().filter(|r| r.text().contains("publishPost")).count(), 1, "sent once");
    assert_eq!(posts.lock().unwrap().iter().filter(|p| p["input"]["title"] == "Lost one").count(), 1);
    assert_eq!(kept["external_id"], "hn2");

    // A refusal arrives as `errors` in a 200 answer: the call fails, once, in Hashnode's words (round five, refused_if).
    net.clear();
    let p = t.post("No", vec![article(json!({"publication": "pub1", "title": "Forbidden"}))], json!({})).await;
    t.upkeep().await;
    let post = t.get("SocialPost", p).await;
    assert_eq!(post["status"], "Failed", "{post:?}");
    assert!(post["failure"].as_str().unwrap().contains("do not have permission to publish to this publication"), "{post:?}");
    assert_eq!(net.seen().iter().filter(|r| r.text().contains("publishPost")).count(), 1, "not sent again");

    net.clear();
    t.delete_remote(&out).await;
    assert!(net.seen()[0].text().contains("removePost") && posts.lock().unwrap().iter().all(|p| p["id"] != "hn1"));
    let checked = t.act(&t.manager, "SocialAccount", me, "check", Value::Null).await.unwrap();
    assert_eq!(checked["read"]["display_name"], "Northwind", "{checked}");
}

// ───────────── Tumblr ─────────────

async fn tumblr(t: &T) {
    // API v2 (tumblr.com/docs/en/api/v2): OAuth 2, /user/info, NPF posts (`content` blocks; with files a multipart request
    // whose `json` part names each file by an `identifier`), /blog/{id}/posts?npf=true, post/delete.
    let posts: Arc<Mutex<Vec<Value>>> = Arc::default();
    let lose: Arc<Mutex<Option<String>>> = Arc::default();
    let (p2, l2) = (posts.clone(), lose.clone());
    let net = fake(move |r| {
        let err = |code: u16, title: &str, detail: &str| status(code, json!({"meta": {"status": code, "msg": title}, "response": [], "errors": [{"title": title, "code": 6000, "detail": detail}]}));
        if r.path() == "/v2/oauth2/token" {
            let f = r.form();
            if f.get("code").map(String::as_str) != Some("CODE-north") || f.get("client_secret").map(String::as_str) != Some("tumblr-secret") || f.get("grant_type").map(String::as_str) != Some("authorization_code") {
                return status(400, json!({"error": "invalid_grant"}));
            }
            return ok(json!({"access_token": "tb-token", "token_type": "bearer", "expires_in": 2520, "refresh_token": "tb-refresh"}));
        }
        if r.header("authorization") != "Bearer tb-token" {
            return err(401, "Unauthorized", "Token invalid");
        }
        let mut posts = p2.lock().unwrap();
        let q = r.query();
        match (r.method.as_str(), r.path()) {
            ("GET", "/v2/user/info") => ok(json!({"meta": {"status": 200}, "response": {"user": {"name": "northwind", "blogs": [
                {"name": "northwind", "title": "Northwind Notes", "uuid": "t:1"}, {"name": "side", "title": "", "uuid": "t:2"}]}}})),
            ("GET", "/v2/blog/northwind/info") => ok(json!({"response": {"blog": {"title": "Northwind Notes", "name": "northwind", "followers": 88}}})),
            ("POST", "/v2/blog/northwind/posts") => {
                let (body, files) = if r.header("content-type").starts_with("multipart/form-data") {
                    let body: Value = serde_json::from_str(&r.part("json").expect("a json part").text()).unwrap();
                    let files: Vec<Value> = r.parts().iter().filter(|p| p.name != "json").map(|p| json!({"name": p.name, "same": p.content == PNG || p.content == MP4, "type": p.kind})).collect();
                    (body, files)
                } else {
                    (r.json(), vec![])
                };
                let blocks = body["content"].as_array().expect("blocks").clone();
                if blocks.iter().any(|b| b["text"] == "Forbidden") {
                    return err(403, "Forbidden", "You do not have permission to post to this blog.");
                }
                for b in &blocks {
                    let media = if b["type"] == "image" { b["media"][0].clone() } else { b["media"].clone() };
                    if b["type"] != "text" {
                        assert!(files.iter().any(|f| f["name"] == media["identifier"]), "every block names a part: {body}");
                    }
                }
                let id = format!("7000{}", posts.len() + 1);
                posts.push(json!({"id_string": id, "timestamp": Utc::now().timestamp(), "content": blocks, "tags": body["tags"], "state": body["state"], "files": files, "note_count": 12}));
                if l2.lock().unwrap().as_deref() == blocks[0]["text"].as_str() {
                    *l2.lock().unwrap() = None;
                    return Resp::Lost;
                }
                Resp::Answer(201, vec![], json!({"meta": {"status": 201, "msg": "Created"}, "response": {"id": 7000 + posts.len(), "id_string": id, "state": "published"}}).to_string())
            }
            ("GET", "/v2/blog/northwind/posts") => {
                assert_eq!(q.get("npf").map(String::as_str), Some("true"));
                let list: Vec<Value> = posts.iter().rev().filter(|p| q.get("id").is_none_or(|i| p["id_string"] == i.as_str())).cloned().collect();
                ok(json!({"response": {"posts": list}}))
            }
            ("POST", "/v2/blog/northwind/post/delete") => {
                let id = r.form()["id"].clone();
                posts.retain(|p| p["id_string"] != id.as_str());
                ok(json!({"meta": {"status": 200}, "response": {"id": id}}))
            }
            _ => err(404, "Not Found", "no such route"),
        }
    })
    .await;
    let conn = t
        .connect(
            "tumblr_north",
            "tumblr",
            &[("https://api.tumblr.com", &net.base), ("https://www.tumblr.com", &net.base)],
            json!({"client_secret": "tumblr-secret"}),
            |d| {
                d["auth"]["provider"]["client_id"] = json!("tumblr-id");
            },
        )
        .await;
    t.sign_in(conn, "CODE-north").await;
    // Connecting: the blogs the sign-in reaches are the accounts to pick from.
    let blog = t.account("Northwind Notes", "northwind", conn, "northwind").await;
    let rules = t.rules(blog).await;
    assert_eq!((rules["name"].as_str(), rules["text"]["format"].as_str()), (Some("Tumblr"), Some("plain")));
    let reached = t.act(&t.manager, "SocialAccount", blog, "reachable", Value::Null).await.unwrap();
    assert_eq!(reached["accounts"][1]["name"], "side", "a blog without a title is named by its address");

    // Text: a block for each paragraph, tags as given, the link at the end of the last.
    let p = t
        .post(
            "First paragraph.\n\nSecond paragraph.",
            vec![target_with(blog, "post", json!({"tags": "spring, launch"}))],
            json!({"link": "https://northwind.example/spring"}),
        )
        .await;
    let out = t.out(p, blog).await;
    assert_eq!((out["external_id"].as_str(), out["permalink"].as_str()), (Some("northwind:70001"), Some("https://northwind.tumblr.com/post/70001")));
    {
        let post = posts.lock().unwrap()[0].clone();
        assert_eq!(
            post["content"],
            json!([{"type": "text", "text": "First paragraph."}, {"type": "text", "text": "Second paragraph. https://northwind.example/spring"}])
        );
        assert_eq!((post["tags"].as_str(), post["state"].as_str()), (Some("spring, launch"), Some("published")));
    }

    // Two pictures and a clip in one post: the blocks name the parts, the parts are the files.
    net.clear();
    let p = t
        .post("Gallery", vec![target(blog)], json!({"media": [t.media(&t.png, "front"), t.media(&t.png, "back"), json!({"item": 1, "file": t.mp4["url"]})]}))
        .await;
    let gallery = t.out(p, blog).await;
    let sent = net.to("POST", "/posts");
    assert_eq!(sent.len(), 1, "one request: {:?}", net.order());
    {
        let post = posts.lock().unwrap().last().unwrap().clone();
        let c = post["content"].as_array().unwrap();
        assert_eq!(
            (c[0]["text"].as_str(), c[1]["type"].as_str(), c[1]["alt_text"].as_str(), c[2]["alt_text"].as_str(), c[3]["type"].as_str()),
            (Some("Gallery"), Some("image"), Some("front"), Some("back"), Some("video"))
        );
        assert_eq!(
            (c[1]["media"][0]["identifier"].as_str(), c[1]["media"][0]["type"].as_str(), c[3]["media"]["identifier"].as_str(), c[3]["media"]["type"].as_str()),
            (Some("f0"), Some("image/png"), Some("f2"), Some("video/mp4"))
        );
        assert_eq!(post["files"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect::<Vec<_>>(), ["f0", "f1", "f2"]);
        assert!(post["files"].as_array().unwrap().iter().all(|f| f["same"] == true), "the stored files, byte for byte");
    }

    // A lost answer: the post was made; the call finds it in the blog's latest posts by its first paragraph.
    *lose.lock().unwrap() = Some("Lost one".into());
    net.clear();
    let p = t.post("Lost one", vec![target(blog)], json!({})).await;
    let kept = t.out(p, blog).await;
    assert!(kept["sent_at"].is_string(), "{kept:?}");
    assert_eq!(net.to("POST", "/posts").len(), 1, "sent once");
    assert_eq!(posts.lock().unwrap().iter().filter(|p| p["content"][0]["text"] == "Lost one").count(), 1);

    // A refusal, in Tumblr's words.
    let p = t.post("Forbidden", vec![target(blog)], json!({})).await;
    t.upkeep().await;
    let post = t.get("SocialPost", p).await;
    assert!(post["failure"].as_str().unwrap().contains("do not have permission to post to this blog"), "{post:?}");

    // Numbers: the notes of a post.
    t.later_upkeep().await;
    let numbers = t.rows("SocialMetric", json!({})).await;
    assert!(numbers.iter().any(|m| m["engagements"] == 12), "{numbers:?}");

    net.clear();
    t.delete_remote(&gallery).await;
    assert_eq!(net.order(), ["POST /v2/blog/northwind/post/delete"]);
    assert_eq!(net.seen()[0].form()["id"], gallery["external_id"].as_str().unwrap().split(':').nth(1).unwrap());
    let checked = t.act(&t.manager, "SocialAccount", blog, "check", Value::Null).await.unwrap();
    assert_eq!(checked["read"]["display_name"], "Northwind Notes", "{checked}");
}

// ───────────── Lemmy ─────────────

async fn lemmy(t: &T) {
    // HTTP API v3 (join-lemmy.org/api): /user/login for a jwt, /site, /community/list, /search, /pictrs/image (field
    // `images[]`), /post, /post/list, /comment, /comment/list, /post/delete, /comment/delete.
    let posts: Arc<Mutex<Vec<Value>>> = Arc::default();
    let comments: Arc<Mutex<Vec<Value>>> = Arc::default();
    let logins: Arc<Mutex<usize>> = Arc::default();
    let lose: Arc<Mutex<Option<String>>> = Arc::default();
    let (p2, c2, g2, l2) = (posts.clone(), comments.clone(), logins.clone(), lose.clone());
    let net = fake(move |r| {
        let err = |code: u16, e: &str| status(code, json!({"error": e}));
        if r.path() == "/api/v3/user/login" {
            let b = r.json();
            if b["username_or_email"] != "northwind" || b["password"] != "lemmy-pass" {
                return err(400, "incorrect_login");
            }
            *g2.lock().unwrap() += 1;
            return ok(json!({"jwt": "JWT-1", "registration_created": false, "verify_email_sent": false}));
        }
        if r.header("authorization") != "Bearer JWT-1" {
            return err(400, "not_logged_in");
        }
        let mut posts = p2.lock().unwrap();
        let mut comments = c2.lock().unwrap();
        let q = r.query();
        let community = |id: i64, title: &str| json!({"community": {"id": id, "name": title.to_lowercase(), "title": title}});
        match (r.method.as_str(), r.path()) {
            ("GET", "/api/v3/site") => ok(json!({"my_user": {"local_user_view": {"person": {"id": 5, "name": "northwind", "display_name": "Northwind", "avatar": "https://lemmy.test/pictrs/image/me.png"}}}})),
            ("GET", "/api/v3/community/list") => ok(json!({"communities": [community(11, "Linux"), community(12, "Rust")]})),
            ("GET", "/api/v3/search") => {
                assert_eq!((q["q"].as_str(), q["type_"].as_str()), ("ru", "Communities"));
                ok(json!({"communities": [community(12, "Rust")]}))
            }
            ("POST", "/pictrs/image") => {
                let f = r.part("images[]").expect("an images[] part");
                assert_eq!(f.content, PNG);
                ok(json!({"msg": "ok", "files": [{"file": "abc123.png", "delete_token": "d"}]}))
            }
            ("POST", "/api/v3/post") => {
                let b = r.json();
                if b["name"] == "Forbidden" {
                    return err(400, "language_not_allowed");
                }
                let id = 300 + posts.len() as i64;
                posts.push(json!({"post": {"id": id, "name": b["name"], "ap_id": format!("https://lemmy.test/post/{id}"), "published": Utc::now().format("%Y-%m-%dT%H:%M:%S%.6fZ").to_string()}, "input": b}));
                if l2.lock().unwrap().as_deref() == b["name"].as_str() {
                    *l2.lock().unwrap() = None;
                    return Resp::Lost;
                }
                ok(json!({"post_view": {"post": {"id": id, "ap_id": format!("https://lemmy.test/post/{id}")}}}))
            }
            ("GET", "/api/v3/post/list") => {
                assert_eq!(q.get("sort").map(String::as_str), Some("New"));
                ok(json!({"posts": posts.iter().rev().map(|p| json!({"post": p["post"]})).collect::<Vec<_>>()}))
            }
            ("GET", "/api/v3/post") => ok(json!({"post_view": {"counts": {"upvotes": 7, "downvotes": 1, "comments": 2, "score": 6}}})),
            ("POST", "/api/v3/comment") => {
                let b = r.json();
                let id = 500 + comments.len() as i64;
                comments.push(json!({"comment": {"id": id, "content": b["content"], "published": Utc::now().format("%Y-%m-%dT%H:%M:%S%.6fZ").to_string()}, "post_id": b["post_id"]}));
                if l2.lock().unwrap().as_deref() == b["content"].as_str() {
                    *l2.lock().unwrap() = None;
                    return Resp::Lost;
                }
                ok(json!({"comment_view": {"comment": {"id": id}}}))
            }
            ("GET", "/api/v3/comment/list") => ok(json!({"comments": comments.iter().rev().filter(|c| c["post_id"].as_i64().map(|n| n.to_string()).as_deref() == Some(q["post_id"].as_str())).map(|c| json!({"comment": c["comment"]})).collect::<Vec<_>>()})),
            ("POST", "/api/v3/post/delete") => {
                let id = r.json()["post_id"].as_i64().unwrap();
                posts.retain(|p| p["post"]["id"] != id);
                ok(json!({}))
            }
            ("POST", "/api/v3/comment/delete") => {
                let id = r.json()["comment_id"].as_i64().unwrap();
                comments.retain(|c| c["comment"]["id"] != id);
                ok(json!({}))
            }
            _ => err(404, "not_found"),
        }
    })
    .await;
    let conn =
        t.connect("lemmy_north", "lemmy", &[("https://lemmy.example", &net.base)], json!({"username": "northwind", "password": "lemmy-pass"}), |_| {}).await;
    // Connecting: a session from the account's user name and password, on first use; the user is the account.
    let me = t.account("Northwind Lemmy", "northwind", conn, "5").await;
    assert_eq!(*logins.lock().unwrap(), 1, "signed in once, and the session kept");
    let rules = t.rules(me).await;
    assert_eq!((rules["name"].as_str(), rules["follow_ups"]["as"].as_str()), (Some("Lemmy"), Some("comment")));
    let all = t.act(&t.author, "SocialAccount", me, "choices", json!({"setting": "community"})).await.unwrap();
    assert_eq!(all["choices"], json!([{"value": "11", "label": "Linux"}, {"value": "12", "label": "Rust"}]));
    let found = t.act(&t.author, "SocialAccount", me, "choices", json!({"setting": "community", "query": "ru"})).await.unwrap();
    assert_eq!(found["choices"], json!([{"value": "12", "label": "Rust"}]), "searched when something was typed");
    let post_in = |settings: Value| target_with(me, "post", settings);

    // A link post with a picture as its thumbnail, and a comment as a follow-up.
    let p = t
        .post(
            "We shipped **Spring**.",
            vec![post_in(json!({"community": "12", "title": "Spring is here"}))],
            json!({"link": "https://northwind.example/spring", "media": [t.media(&t.png, "A cat")], "items": [{"text": "More details below"}]}),
        )
        .await;
    let out = t.out(p, me).await;
    assert_eq!((out["external_id"].as_str(), out["permalink"].as_str()), (Some("300"), Some("https://lemmy.test/post/300")));
    {
        let i = posts.lock().unwrap()[0]["input"].clone();
        assert_eq!((i["name"].as_str(), i["community_id"].as_i64(), i["body"].as_str()), (Some("Spring is here"), Some(12), Some("We shipped **Spring**.")));
        assert_eq!((i["url"].as_str(), i["alt_text"].as_str()), (Some("https://northwind.example/spring"), Some("A cat")));
        assert_eq!(i["custom_thumbnail"], format!("{}/pictrs/image/abc123.png", net.base), "the uploaded picture, as the thumbnail of the link");
        let c = comments.lock().unwrap()[0].clone();
        assert_eq!((c["comment"]["content"].as_str(), c["post_id"].as_i64()), (Some("More details below"), Some(300)));
    }
    assert!(net.order().iter().position(|o| o == "POST /pictrs/image") < net.order().iter().position(|o| o == "POST /api/v3/post"), "the picture first");
    // A picture and no link: the picture is the post.
    let p = t.post("Just a picture", vec![post_in(json!({"community": "12", "title": "Photo"}))], json!({"media": [t.media(&t.png, "")]})).await;
    t.out(p, me).await;
    assert_eq!(posts.lock().unwrap()[1]["input"]["url"], format!("{}/pictrs/image/abc123.png", net.base));

    // A lost answer on the post, and on a comment: both found again by what they said, since they began.
    *lose.lock().unwrap() = Some("Lost one".into());
    net.clear();
    let p = t.post("Lost", vec![post_in(json!({"community": "12", "title": "Lost one"}))], json!({})).await;
    let kept = t.out(p, me).await;
    assert!(kept["sent_at"].is_string() && net.to("POST", "/api/v3/post").len() == 1, "sent once");
    *lose.lock().unwrap() = Some("Lost comment".into());
    let p = t.post("Body", vec![post_in(json!({"community": "12", "title": "With comment"}))], json!({"items": [{"text": "Lost comment"}]})).await;
    t.out(p, me).await;
    assert_eq!(comments.lock().unwrap().iter().filter(|c| c["comment"]["content"] == "Lost comment").count(), 1, "one comment");

    // A refusal, in Lemmy's error code.
    let p = t.post("No", vec![post_in(json!({"community": "12", "title": "Forbidden"}))], json!({})).await;
    t.upkeep().await;
    let post = t.get("SocialPost", p).await;
    assert!(post["failure"].as_str().unwrap().contains("language_not_allowed"), "{post:?}");

    t.later_upkeep().await;
    assert!(t.rows("SocialMetric", json!({})).await.iter().any(|m| m["engagements"] == 10), "7 + 1 + 2");
    net.clear();
    t.delete_remote(&out).await;
    assert_eq!(net.order(), ["POST /api/v3/comment/delete", "POST /api/v3/post/delete"], "the comment first, then the post");
    assert_eq!(net.seen()[0].json(), json!({"comment_id": 500, "deleted": true}));
    let checked = t.act(&t.manager, "SocialAccount", me, "check", Value::Null).await.unwrap();
    assert_eq!(checked["read"]["display_name"], "Northwind", "{checked}");
    assert_eq!(*logins.lock().unwrap(), 1, "still one session");
}

/// social-1: what Lemmy sends the account (`GET /user/replies`, `/user/mention`, `/private_message/list`; Lemmy 0.19's
/// `crates/api_common` and `src/api_routes_http.rs`), and the answers (`POST /comment` with `parent_id`, `POST /private_message`).
async fn lemmy_inbox(t: &T) {
    let sent: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
    let s2 = sent.clone();
    let net = fake(move |r| {
        let me = json!({"id": 5, "name": "northwind"});
        match (r.method.as_str(), r.path()) {
            ("POST", "/api/v3/user/login") => ok(json!({"jwt": "JWT-1"})),
            _ if r.header("authorization") != "Bearer JWT-1" => status(400, json!({"error": "not_logged_in"})),
            ("GET", "/api/v3/site") => ok(json!({"my_user": {"local_user_view": {"person": {"id": 5, "name": "northwind", "display_name": "Northwind"}}}})),
            ("GET", "/api/v3/user/replies") => ok(json!({"replies": [{"comment_reply": {"id": 9}, "comment": {"id": 300, "content": "Love it"}, "creator": {"id": 21, "name": "ivy"}, "post": {"id": 70}}]})),
            // The same comment is a mention too: its number must not make one message of the two.
            ("GET", "/api/v3/user/mention") => ok(json!({"mentions": [{"person_mention": {"id": 4}, "comment": {"id": 300, "content": "@northwind see this"}, "creator": {"id": 22, "name": "bo"}, "post": {"id": 71}}]})),
            ("GET", "/api/v3/private_message/list") => {
                // Lemmy lists sent and received messages together unless only the unread are asked for.
                let mut all = vec![json!({"private_message": {"id": 300, "content": "hello there"}, "creator": {"id": 23, "name": "cy"}, "recipient": me})];
                if r.query().get("unread_only").map(String::as_str) != Some("true") {
                    all.push(json!({"private_message": {"id": 301, "content": "our own answer"}, "creator": me, "recipient": {"id": 23, "name": "cy"}}));
                }
                ok(json!({"private_messages": all}))
            }
            ("POST", "/api/v3/comment") => {
                s2.lock().unwrap().push(("comment".into(), r.json()));
                ok(json!({"comment_view": {"comment": {"id": 901}}}))
            }
            ("POST", "/api/v3/private_message") => {
                s2.lock().unwrap().push(("private".into(), r.json()));
                ok(json!({"private_message_view": {"private_message": {"id": 902}}}))
            }
            _ => status(404, json!({"error": "not_found"})),
        }
    })
    .await;
    let conn =
        t.connect("lemmy_inbox", "lemmy", &[("https://lemmy.example", &net.base)], json!({"username": "northwind", "password": "lemmy-pass"}), |_| {}).await;
    let me = t.account("Lemmy inbox", "northwind", conn, "5").await;
    let mine = |rows: Vec<Doc>| rows.into_iter().filter(|m| m["via_connection"] == conn.to_string()).collect::<Vec<_>>();
    for _ in 0..2 {
        for pull in ["replies", "mentions", "private_messages"] {
            t.k.pull_now(&t.admin, conn, pull).await.unwrap();
            t.work().await;
        }
    }
    let got = mine(t.rows("SocialMessage", json!({})).await);
    let mut seen: Vec<(String, String, String)> =
        got.iter().map(|m| (m["external_id"].as_str().unwrap().into(), m["kind"].as_str().unwrap().into(), m["author"].as_str().unwrap().into())).collect();
    seen.sort();
    assert_eq!(
        seen,
        [("300", "Comment", "ivy"), ("mention:300", "Mention", "bo"), ("pm:300", "Direct", "cy")].map(|(a, b, c)| (
            a.to_string(),
            b.to_string(),
            c.to_string()
        )),
        "one of each kind, found again by their ids when pulled twice, the account's own message left out: {got:?}"
    );
    assert!(
        net.to("GET", "/private_message/list").iter().all(|r| r.query().get("unread_only").map(String::as_str) == Some("true")),
        "the request asked for received messages only"
    );
    let by = |id: &str| uid(&got.iter().find(|m| m["external_id"] == id).unwrap()["id"]);
    // An answer to a comment is a comment under it; an answer to a private message is a private message.
    t.act(&t.author, "SocialMessage", by("300"), "reply", json!({"reply": "Thank you!"})).await.unwrap();
    t.act(&t.author, "SocialMessage", by("pm:300"), "reply", json!({"reply": "Hi cy"})).await.unwrap();
    t.work().await;
    let mut out = sent.lock().unwrap().clone();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(out.len(), 2, "{out:?}");
    assert_eq!(out[0], ("comment".to_string(), json!({"content": "Thank you!", "post_id": 70, "parent_id": 300})), "under the comment, on its post");
    assert_eq!(out[1], ("private".to_string(), json!({"content": "Hi cy", "recipient_id": 23})));
    let _ = me;
}

/// social-1: WordPress comments (`GET /wp/v2/comments` with `author_exclude`, `status`, `type`, `orderby`, `per_page`; `POST /comments`
/// with `post`, `parent`, `content`; developer.wordpress.org/rest-api, wordpress-develop's comments controller).
async fn wordpress_inbox(t: &T) {
    let sent: Arc<Mutex<Vec<Value>>> = Arc::default();
    let base: Arc<Mutex<String>> = Arc::default();
    let (s2, b2) = (sent.clone(), base.clone());
    let net = fake(move |r| {
        let want = format!("Basic {}", b64(b"editor:abcd efgh ijkl mnop"));
        if r.header("authorization") != want {
            return status(401, json!({"code": "rest_not_logged_in", "message": "no"}));
        }
        let q = r.query();
        match (r.method.as_str(), r.path()) {
            ("GET", "/wp-json/") => ok(json!({"name": "Northwind Blog", "url": b2.lock().unwrap().clone(), "home": "https://blog.test"})),
            ("GET", "/wp-json/wp/v2/comments") => {
                // The site's own user (7) is left out only when the request says so; unapproved comments only when asked for.
                let mut all = vec![
                    json!({"id": 31, "post": 12, "author": 0, "author_name": "Ivy", "content": {"rendered": "<p>Love the <b>colours</b> &amp; the light</p>"}}),
                    json!({"id": 32, "post": 14, "author": 9, "author_name": "Bo", "content": {"rendered": "<p>Second</p>"}}),
                    json!({"id": 33, "post": 12, "author": 7, "author_name": "Editor", "content": {"rendered": "<p>Thanks, Ivy</p>"}}),
                ];
                if q.get("author_exclude").map(String::as_str) == Some("7") {
                    all.retain(|c| c["author"] != 7);
                }
                if q.get("status").map(String::as_str) != Some("approve") {
                    all.push(json!({"id": 34, "post": 12, "author": 0, "author_name": "Spam", "content": {"rendered": "<p>buy</p>"}}));
                }
                ok(json!(all))
            }
            ("POST", "/wp-json/wp/v2/comments") => {
                s2.lock().unwrap().push(r.json());
                ok(json!({"id": 77}))
            }
            _ => status(404, json!({"code": "rest_no_route", "message": "none"})),
        }
    })
    .await;
    *base.lock().unwrap() = net.base.clone();
    let conn = t
        .connect(
            "wordpress_inbox",
            "wordpress",
            &[("https://wordpress.example", &net.base), ("REPLACE-WITH-THE-WORDPRESS-USER-ID", "7")],
            json!({"application_password": "abcd efgh ijkl mnop"}),
            |d| d["auth"]["username"] = json!("editor"),
        )
        .await;
    let _blog = t.account("WordPress inbox", "blog", conn, &net.base).await;
    for _ in 0..2 {
        t.k.pull_now(&t.admin, conn, "comments").await.unwrap();
        t.work().await;
    }
    let got: Vec<Doc> = t.rows("SocialMessage", json!({})).await.into_iter().filter(|m| m["via_connection"] == conn.to_string()).collect();
    let mut seen: Vec<(String, String, String, String)> = got
        .iter()
        .map(|m| {
            (
                m["external_id"].as_str().unwrap().into(),
                m["kind"].as_str().unwrap().into(),
                m["text"].as_str().unwrap().into(),
                m["post_external_id"].as_str().unwrap().into(),
            )
        })
        .collect();
    seen.sort();
    assert_eq!(
        seen,
        [("31", "Comment", "Love the colours & the light", "posts:12"), ("32", "Comment", "Second", "posts:14")].map(|(a, b, c, d)| (
            a.to_string(),
            b.to_string(),
            c.to_string(),
            d.to_string()
        )),
        "two comments by others without their tags, the site's own and an unapproved one left out, pulled twice and still two: {got:?}"
    );
    let asked = net.to("GET", "/wp/v2/comments");
    assert!(
        asked.len() >= 2
            && asked
                .iter()
                .all(|r| r.query().get("author_exclude").map(String::as_str) == Some("7") && r.query().get("status").map(String::as_str) == Some("approve"))
    );
    t.act(&t.author, "SocialMessage", uid(&got.iter().find(|m| m["external_id"] == "31").unwrap()["id"]), "reply", json!({"reply": "Thank you!"}))
        .await
        .unwrap();
    t.work().await;
    assert_eq!(*sent.lock().unwrap(), [json!({"post": 12, "parent": 31, "content": "Thank you!"})], "a comment on that post, under that comment");
}

/// social-1: Tumblr's notifications of a blog, narrowed to replies by `types[]` (tumblr.com/docs/en/api/v2), no answer to a note.
async fn tumblr_inbox(t: &T) {
    let net = fake(move |r| {
        if r.path() == "/v2/oauth2/token" {
            return ok(json!({"access_token": "tb-token", "token_type": "bearer", "expires_in": 2520, "refresh_token": "tb-refresh"}));
        }
        if r.header("authorization") != "Bearer tb-token" {
            return status(401, json!({"meta": {"status": 401}}));
        }
        match (r.method.as_str(), r.path()) {
            ("GET", "/v2/user/info") => ok(json!({"meta": {"status": 200}, "response": {"user": {"name": "northwind", "blogs": [{"name": "northwind", "title": "Northwind Notes"}]}}})),
            ("GET", "/v2/blog/northwind/notifications") => {
                let mut all = vec![json!({"id": 5001, "type": "reply", "timestamp": 1790000000, "from_tumblelog_name": "ivy", "post_id": "88", "reply_text": "Love the colours!"})];
                // Likes arrive only when the type filter is missing.
                if !r.target.contains("types[]=reply") && !r.target.contains("types%5B%5D=reply") {
                    all.push(json!({"id": 5002, "type": "like", "timestamp": 1790000001, "from_tumblelog_name": "bo", "post_id": "88"}));
                }
                ok(json!({"meta": {"status": 200}, "response": {"notifications": all}}))
            }
            _ => status(404, json!({"meta": {"status": 404}})),
        }
    })
    .await;
    let conn = t
        .connect(
            "tumblr_inbox",
            "tumblr",
            &[("https://api.tumblr.com", &net.base), ("https://www.tumblr.com", &net.base)],
            json!({"client_secret": "tumblr-secret"}),
            |d| d["auth"]["provider"]["client_id"] = json!("tumblr-id"),
        )
        .await;
    t.sign_in(conn, "CODE-north").await;
    let _blog = t.account("Tumblr inbox", "northwind", conn, "northwind").await;
    for _ in 0..2 {
        t.k.pull_now(&t.admin, conn, "notifications").await.unwrap();
        t.work().await;
    }
    let got: Vec<Doc> = t.rows("SocialMessage", json!({})).await.into_iter().filter(|m| m["via_connection"] == conn.to_string()).collect();
    assert_eq!(got.len(), 1, "the reply once, the like not at all: {got:?} {:?} {:?}", t.k.connection_pulls(&t.admin, conn).await.unwrap(), net.order());
    assert_eq!(
        (got[0]["external_id"].as_str(), got[0]["kind"].as_str(), got[0]["author"].as_str(), got[0]["text"].as_str()),
        (Some("5001"), Some("Comment"), Some("ivy"), Some("Love the colours!"))
    );
    // Tumblr's API offers no answer to a note: the inbox says so in its own words.
    let refused = t.act(&t.author, "SocialMessage", uid(&got[0]["id"]), "reply", json!({"reply": "Thanks"})).await;
    assert!(refused.is_err_and(|e| e.to_string().contains("cannot reply")));
}

/// social-1: Neynar's notifications (`GET /v2/farcaster/notifications?fid=&type=replies,mentions`; docs.neynar.com) and a cast under one.
async fn farcaster_inbox(t: &T) {
    let casts: Arc<Mutex<Vec<Value>>> = Arc::default();
    let c2 = casts.clone();
    let net = fake(move |r| {
        if r.header("x-api-key") != "neynar-key" {
            return status(401, json!({"message": "Invalid API key"}));
        }
        let q = r.query();
        match (r.method.as_str(), r.path()) {
            ("GET", "/v2/farcaster/signer") => ok(json!({"status": "approved", "fid": 3})),
            ("GET", "/v2/farcaster/user/bulk") => ok(json!({"users": [{"fid": 3, "username": "northwind", "display_name": "Northwind", "pfp_url": "https://p.test/n.png", "follower_count": 9}]})),
            ("GET", "/v2/farcaster/notifications") => {
                if q.get("fid").map(String::as_str) != Some("3") {
                    return status(400, json!({"message": "fid"}));
                }
                let cast = |h: &str, who: &str, fid: i64, text: &str, parent: Value| json!({"hash": h, "text": text, "author": {"fid": fid, "username": who}, "parent_hash": parent});
                let mut all = vec![
                    json!({"type": "reply", "cast": cast("0xr1", "ivy", 11, "Love it", json!("0xours"))}),
                    json!({"type": "mention", "cast": cast("0xm1", "bo", 12, "@northwind look", Value::Null)}),
                ];
                if q.get("type").map(String::as_str) != Some("replies,mentions") {
                    all.push(json!({"type": "likes", "cast": cast("0xl1", "cy", 13, "", json!("0xours"))}));
                }
                ok(json!({"notifications": all, "next": {"cursor": null}}))
            }
            ("POST", "/v2/farcaster/cast") => {
                let b = r.json();
                let mut casts = c2.lock().unwrap();
                if !casts.iter().any(|c| c["idem"] == b["idem"]) {
                    casts.push(b.clone());
                }
                ok(json!({"success": true, "cast": {"hash": format!("0xnew{}", casts.len())}}))
            }
            _ => status(404, json!({"message": "no such route"})),
        }
    })
    .await;
    let conn = t
        .connect(
            "farcaster_inbox",
            "farcaster",
            &[("https://api.neynar.com", &net.base), ("REPLACE-WITH-THE-FID", "3")],
            json!({"api_key": "neynar-key", "signer_uuid": "signer-uuid-1"}),
            |_| {},
        )
        .await;
    let _me = t.account("Farcaster inbox", "northwind", conn, "3").await;
    for _ in 0..2 {
        t.k.pull_now(&t.admin, conn, "notifications").await.unwrap();
        t.work().await;
    }
    let got: Vec<Doc> = t.rows("SocialMessage", json!({})).await.into_iter().filter(|m| m["via_connection"] == conn.to_string()).collect();
    let mut seen: Vec<(String, String, String, Option<String>)> = got
        .iter()
        .map(|m| {
            (
                m["external_id"].as_str().unwrap().into(),
                m["kind"].as_str().unwrap().into(),
                m["author_id"].as_str().unwrap().into(),
                m["post_external_id"].as_str().map(String::from),
            )
        })
        .collect();
    seen.sort();
    assert_eq!(
        seen,
        [("0xm1", "Mention", "12", None), ("0xr1", "Comment", "11", Some("0xours"))].map(|(a, b, c, d)| (
            a.to_string(),
            b.to_string(),
            c.to_string(),
            d.map(String::from)
        )),
        "a reply and a mention, once each, the like left out because the request asked for replies and mentions: {got:?}"
    );
    let r1 = uid(&got.iter().find(|m| m["external_id"] == "0xr1").unwrap()["id"]);
    t.act(&t.author, "SocialMessage", r1, "reply", json!({"reply": "Thank you!"})).await.unwrap();
    t.work().await;
    let casts = casts.lock().unwrap().clone();
    assert_eq!(casts.len(), 1, "{casts:?}");
    assert_eq!((casts[0]["parent"].as_str(), casts[0]["text"].as_str()), (Some("0xr1"), Some("Thank you!")));
    assert!(casts[0]["idem"].as_str().is_some_and(|k| !k.is_empty()), "sent under the call's key: {:?}", casts[0]);
}

/// social-2: the numbers of a post, as the upkeep asks for them (the `metrics` operation, called as Social calls it).
async fn numbers_call(t: &T, conn: Uuid, id: &str) -> ferrum_kernel::Result<Value> {
    ferrum_kernel::connections::call(
        &t.k,
        &t.admin,
        Some("social"),
        &ferrum_kernel::connections::Call {
            connection: conn.to_string(),
            operation: "metrics".into(),
            inputs: json!({"id": id}),
            key: None,
            entity: None,
            record: None,
        },
    )
    .await
}

/// WordPress reports the total of a collection in `X-WP-Total`; asked for one comment a page, so the answer stays small.
async fn wordpress_numbers(t: &T) {
    let net = fake(move |r| {
        if r.header("authorization") != format!("Basic {}", b64(b"editor:abcd efgh ijkl mnop")) {
            return status(401, json!({"code": "rest_not_logged_in", "message": "no"}));
        }
        match (r.method.as_str(), r.path()) {
            ("GET", "/wp-json/wp/v2/comments") => {
                let q = r.query();
                let total = if q.get("post").map(String::as_str) == Some("12") { "7" } else { "0" };
                let items = if total == "7" { json!([{"id": 1, "post": 12}]) } else { json!([]) };
                with_headers(200, &[("X-WP-Total", total), ("X-WP-TotalPages", total)], &items.to_string())
            }
            _ => status(404, json!({"code": "rest_no_route", "message": "none"})),
        }
    })
    .await;
    let conn = t
        .connect("wordpress_numbers", "wordpress", &[("https://wordpress.example", &net.base)], json!({"application_password": "abcd efgh ijkl mnop"}), |d| {
            d["auth"]["username"] = json!("editor")
        })
        .await;
    let seven = numbers_call(t, conn, "posts:12").await.unwrap();
    assert_eq!(
        (seven["engagements"].as_str().or(seven["engagements"].as_i64().map(|_| "7")), seven["impressions"].is_null()),
        (Some("7"), true),
        "the comments of post 12 from the header; no views in WordPress core: {seven}"
    );
    let none = numbers_call(t, conn, "posts:99").await.unwrap();
    assert_eq!(none["engagements"].to_string().trim_matches('"'), "0", "{none}");
    let asked = net.to("GET", "/comments");
    assert_eq!((asked[0].query().get("post").map(String::as_str), asked[0].query().get("per_page").map(String::as_str)), (Some("12"), Some("1")));
}

/// DEV's reactions of an article from the author's own list; an article missing from the list gives no numbers, not an error.
async fn devto_numbers(t: &T) {
    let net = fake(move |r| {
        if r.header("api-key") != "devto-key" {
            return status(401, json!({"error": "unauthorized"}));
        }
        match (r.method.as_str(), r.path()) {
            ("GET", "/api/articles/me/all") => {
                ok(json!([{"id": 901, "positive_reactions_count": 14, "public_reactions_count": 14}, {"id": 902, "positive_reactions_count": 2}]))
            }
            _ => status(404, json!({"error": "not found"})),
        }
    })
    .await;
    let conn = t.connect("devto_numbers", "devto", &[("https://dev.to", &net.base)], json!({"api_key": "devto-key"}), |_| {}).await;
    let got = numbers_call(t, conn, "901").await.unwrap();
    assert_eq!(got["engagements"].to_string().trim_matches('"'), "14", "{got}");
    assert!(got["impressions"].is_null(), "page views are not documented for the list, so none are read: {got}");
    let missing = numbers_call(t, conn, "555").await.unwrap();
    assert!(missing["engagements"].is_null() || missing["engagements"] == "", "an article not in the list leaves its numbers empty: {missing}");
}

/// social-3: like, hide and delete a comment on the network, and snoozing (Lemmy's description, given the three operations).
async fn inbox_acts(t: &T) {
    let calls: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
    let refuse: Arc<Mutex<bool>> = Arc::default();
    let (c2, r2) = (calls.clone(), refuse.clone());
    let net = fake(move |r| {
        let me = json!({"id": 5, "name": "northwind"});
        match (r.method.as_str(), r.path()) {
            ("POST", "/api/v3/user/login") => ok(json!({"jwt": "JWT-1"})),
            _ if r.header("authorization") != "Bearer JWT-1" => status(400, json!({"error": "not_logged_in"})),
            ("GET", "/api/v3/site") => ok(json!({"my_user": {"local_user_view": {"person": {"id": 5, "name": "northwind", "display_name": "Northwind"}}}})),
            ("GET", "/api/v3/user/replies") => ok(json!({"replies": [{"comment_reply": {"id": 9}, "comment": {"id": 400, "content": "Love it"}, "creator": {"id": 21, "name": "ivy"}, "post": {"id": 70}}]})),
            ("GET", "/api/v3/user/mention") => ok(json!({"mentions": [{"person_mention": {"id": 4}, "comment": {"id": 400, "content": "@northwind see this"}, "creator": {"id": 22, "name": "bo"}, "post": {"id": 71}}]})),
            ("GET", "/api/v3/private_message/list") => ok(json!({"private_messages": [{"private_message": {"id": 400, "content": "hello there"}, "creator": {"id": 23, "name": "cy"}, "recipient": me}]})),
            ("POST", "/api/v3/comment") => ok(json!({"comment_view": {"comment": {"id": 901}}})),
            ("POST", p) if p.starts_with("/api/v3/act/") => {
                c2.lock().unwrap().push((p.to_string(), r.header("idempotency-key").to_string()));
                if p.contains("/hide/") && *r2.lock().unwrap() {
                    status(400, json!({"error": "not_allowed_here"}))
                } else {
                    ok(json!({}))
                }
            }
            _ => status(404, json!({"error": "not_found"})),
        }
    })
    .await;
    let conn = t
        .connect("lemmy_acts", "lemmy", &[("https://lemmy.example", &net.base)], json!({"username": "northwind", "password": "lemmy-pass"}), |d| {
            for (name, path) in [("like_comment", "like"), ("hide_comment", "hide"), ("delete_comment", "remove")] {
                d["operations"][name] = json!({"method": "POST", "path": format!("/act/{path}/{{{{ inputs.id }}}}"), "body": "{}", "error_at": "/error", "idempotency_header": "Idempotency-Key", "inputs": ["id"]});
            }
        })
        .await;
    let _acct = t.account("Lemmy acts", "northwind", conn, "5").await;
    for pull in ["replies", "mentions", "private_messages"] {
        t.k.pull_now(&t.admin, conn, pull).await.unwrap();
        t.work().await;
    }
    let got: Vec<Doc> = t.rows("SocialMessage", json!({})).await.into_iter().filter(|m| m["via_connection"] == conn.to_string()).collect();
    let by = |id: &str| uid(&got.iter().find(|m| m["external_id"] == id).unwrap()["id"]);
    let (comment, mention, dm) = (by("400"), by("mention:400"), by("pm:400"));
    let reached = |what: &str| calls.lock().unwrap().iter().filter(|(p, _)| p.contains(what)).count();
    let state = |m: Uuid| t.get("SocialMessage", m);

    // A like reaches the network once, however often it is asked: the gate repeats it, and while it is going out another is refused.
    let like = |key: &'static str| {
        t.k.invoke(&t.author, ferrum_kernel::capability::Invocation::new("social.social_message.like", json!({"id": comment.to_string()})).key(key))
    };
    let first = like("like-1").await.expect("the like is queued");
    let again = like("like-1").await.expect("repeated under its key");
    assert!(!first.repeated && again.repeated, "{first:?} {again:?}");
    assert!(t.act(&t.author, "SocialMessage", comment, "like", json!({})).await.is_err(), "another action is refused while one is going out");
    t.work().await;
    let m = state(comment).await;
    assert!(m["liked_at"].is_string() && m["act_pending"].is_null() && m["act_failure"].is_null(), "{m:?}");
    assert_eq!(reached("/like/400"), 1, "{:?}", calls.lock().unwrap());
    assert!(!calls.lock().unwrap()[0].1.is_empty(), "under the call's key");
    assert!(t.act(&t.author, "SocialMessage", comment, "like", json!({})).await.is_err(), "liked already");

    // Two workers, one like.
    t.act(&t.author, "SocialMessage", mention, "like", json!({})).await.unwrap();
    let mut tx = t.k.db.system_tx().await.unwrap();
    sqlx::query("update job set run_at = now() where status = 'queued' and kind = 'social.inbox_act'").execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    let (a, b) = tokio::join!(t.k.run_jobs_once(4), t.k.run_jobs_once(4));
    a.unwrap();
    b.unwrap();
    t.work().await;
    assert_eq!(reached("/like/mention%3A400"), 1, "the mention's like went out once under two workers: {:?}", calls.lock().unwrap());
    assert!(state(mention).await["liked_at"].is_string());

    // A refusal is shown in the network's words and cleared by a later success.
    *refuse.lock().unwrap() = true;
    t.act(&t.author, "SocialMessage", comment, "hide", json!({})).await.unwrap();
    t.work().await;
    let m = state(comment).await;
    assert!(m["act_failure"].as_str().is_some_and(|f| f.contains("not_allowed_here")) && m["act_pending"].is_null() && m["hidden_at"].is_null(), "{m:?}");
    *refuse.lock().unwrap() = false;
    t.act(&t.author, "SocialMessage", comment, "hide", json!({})).await.unwrap();
    t.work().await;
    let m = state(comment).await;
    assert!(m["hidden_at"].is_string() && m["act_failure"].is_null(), "{m:?}");

    // Only an approver or a manager deletes; the message is then closed.
    assert!(t.act(&t.author, "SocialMessage", comment, "remove", json!({})).await.is_err(), "an author may not delete on the network");
    t.act(&t.manager, "SocialMessage", comment, "remove", json!({})).await.unwrap();
    t.work().await;
    let m = state(comment).await;
    assert!(m["removed_at"].is_string() && m["status"] == "Closed", "{m:?}");

    // A direct message is not liked or hidden; `can` says what is offered.
    assert!(t.act(&t.author, "SocialMessage", dm, "like", json!({})).await.is_err());
    assert!(t.act(&t.author, "SocialMessage", dm, "hide", json!({})).await.is_err());
    let can = t.act(&t.author, "SocialMessage", dm, "can", Value::Null).await.unwrap();
    assert_eq!(can, json!({"reply": true, "like": false, "hide": false, "remove": false}));

    // Snooze: it needs a time ahead; it comes back as it was; a person who reopened it is not overwritten; answering wakes it.
    let later = |h: i64| (Utc::now() + Duration::hours(h)).to_rfc3339();
    t.k.update(&t.author, "SocialMessage", dm, obj(json!({"status": "Assigned", "assigned_to": "author@brands.test"})), None).await.unwrap();
    assert!(t.k.update(&t.author, "SocialMessage", dm, obj(json!({"status": "Snoozed"})), None).await.is_err(), "no time");
    assert!(t.k.update(&t.author, "SocialMessage", dm, obj(json!({"status": "Snoozed", "snoozed_until": later(-1)})), None).await.is_err(), "a time past");
    t.k.update(&t.author, "SocialMessage", dm, obj(json!({"status": "Snoozed", "snoozed_until": later(2)})), None).await.unwrap();
    assert_eq!(state(dm).await["snoozed_from"], "Assigned");
    ferrum_app_social::maintenance_at(&t.k, t.tenant, Utc::now() + Duration::hours(3)).await.unwrap();
    let m = state(dm).await;
    assert!(m["status"] == "Assigned" && m["snoozed_until"].is_null() && m["snoozed_from"].is_null(), "{m:?}");
    t.k.update(&t.author, "SocialMessage", dm, obj(json!({"status": "Snoozed", "snoozed_until": later(2)})), None).await.unwrap();
    t.k.update(&t.author, "SocialMessage", dm, obj(json!({"status": "New"})), None).await.unwrap();
    ferrum_app_social::maintenance_at(&t.k, t.tenant, Utc::now() + Duration::hours(3)).await.unwrap();
    assert_eq!(state(dm).await["status"], "New", "a person who reopened it is not overwritten");
    t.k.update(&t.author, "SocialMessage", mention, obj(json!({"status": "Snoozed", "snoozed_until": later(5)})), None).await.unwrap();
    t.act(&t.author, "SocialMessage", mention, "reply", json!({"reply": "Thanks"})).await.unwrap();
    t.work().await;
    let m = state(mention).await;
    assert!(m["status"] == "Answered" && m["snoozed_until"].is_null() && m["snoozed_from"].is_null(), "answering it wakes it: {m:?}");
}

/// A Lemmy that reads one comment (400) and takes `ops` (Social's name, the path) as acts, each carrying an
/// `Idempotency-Key` when `idem`; `on_act` answers what reaches an act. Gives the fake, the connection and the comment.
async fn acts_net(t: &T, name: &str, cid: i64, ops: &[(&str, &str)], idem: bool, on_act: impl FnMut(&Req) -> Resp + Send + 'static) -> (Fake, Uuid, Uuid) {
    let on_act = Arc::new(Mutex::new(on_act));
    let net = fake(move |r| match (r.method.as_str(), r.path()) {
        ("POST", "/api/v3/user/login") => ok(json!({"jwt": "JWT-1"})),
        _ if r.header("authorization") != "Bearer JWT-1" => status(400, json!({"error": "not_logged_in"})),
        ("GET", "/api/v3/site") => ok(json!({"my_user": {"local_user_view": {"person": {"id": 5, "name": "northwind", "display_name": "Northwind"}}}})),
        ("GET", "/api/v3/user/replies") => {
            ok(json!({"replies": [{"comment_reply": {"id": 9}, "comment": {"id": cid, "content": "Love it"}, "creator": {"id": 21, "name": "ivy"}, "post": {"id": 70}}]}))
        }
        ("POST", p) if p.starts_with("/api/v3/act/") => (on_act.lock().unwrap())(r),
        _ => status(404, json!({"error": "not_found"})),
    })
    .await;
    let ops: Vec<(String, String)> = ops.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    let conn = t
        .connect(name, "lemmy", &[("https://lemmy.example", &net.base)], json!({"username": "northwind", "password": "lemmy-pass"}), move |d| {
            for (op, path) in &ops {
                let mut o = json!({"method": "POST", "path": format!("/act/{path}/{{{{ inputs.id }}}}"), "body": "{}", "error_at": "/error", "inputs": ["id"]});
                if idem {
                    o["idempotency_header"] = json!("Idempotency-Key");
                }
                d["operations"][op] = o;
            }
        })
        .await;
    t.account(name, "northwind", conn, "5").await;
    t.k.pull_now(&t.admin, conn, "replies").await.unwrap();
    t.work().await;
    let comment = t
        .rows("SocialMessage", json!({}))
        .await
        .into_iter()
        .find(|m| m["via_connection"] == conn.to_string() && m["external_id"].as_str().is_some_and(|e| e == cid.to_string()))
        .expect("the comment was read");
    (net, conn, uid(&comment["id"]))
}

/// One round of the act jobs, due now, run once: what a worker does in a turn.
async fn act_turn(t: &T) {
    let mut tx = t.k.db.system_tx().await.unwrap();
    sqlx::query("update job set run_at = now() where status = 'queued' and kind = 'social.inbox_act'").execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    t.k.run_jobs_once(4).await.unwrap();
}

/// social-3, the faults: an act whose answer is lost is sent again under the same key; a 429 is waited out, not hammered;
/// a connection without the operation offers none; a snoozed message that was moved on is not woken over.
async fn inbox_acts_faults(t: &T) {
    let state = |m: Uuid| t.get("SocialMessage", m);

    // A lost answer: the network took the like, the sender never heard. The same call goes again under the same key and
    // the network, which knows the key, does it once.
    let taken: Arc<Mutex<Vec<String>>> = Arc::default();
    let (tk, lose) = (taken.clone(), Arc::new(Mutex::new(true)));
    let (net, _conn, comment) = acts_net(t, "lemmy_lost", 501, &[("like_comment", "like")], true, move |r| {
        let key = r.header("idempotency-key").to_string();
        if !tk.lock().unwrap().contains(&key) {
            tk.lock().unwrap().push(key);
        }
        if std::mem::replace(&mut *lose.lock().unwrap(), false) { Resp::Lost } else { ok(json!({})) }
    })
    .await;
    t.act(&t.author, "SocialMessage", comment, "like", json!({})).await.unwrap();
    t.work().await;
    let sent = net.to("POST", "/act/like/");
    assert_eq!(sent.len(), 2, "sent again after the lost answer: {:?}", net.order());
    assert!(!sent[0].header("idempotency-key").is_empty(), "a key goes with the call");
    assert_eq!(sent[0].header("idempotency-key"), sent[1].header("idempotency-key"), "under the same key");
    assert_eq!(taken.lock().unwrap().len(), 1, "one act for the network: one key");
    let m = state(comment).await;
    assert!(m["liked_at"].is_string() && m["act_pending"].is_null() && m["act_failure"].is_null(), "liked at the second try: {m:?}");

    // The same lost answer on an act whose operation names no idempotency header: still sent again (the platform keeps its
    // own call key, the network is told nothing), and it ends done. Hiding is the same however often it is asked.
    let lose = Arc::new(Mutex::new(true));
    let (net, _c, comment) = acts_net(t, "lemmy_nokey", 502, &[("hide_comment", "hide")], false, move |_| {
        if std::mem::replace(&mut *lose.lock().unwrap(), false) { Resp::Lost } else { ok(json!({})) }
    })
    .await;
    t.act(&t.author, "SocialMessage", comment, "hide", json!({})).await.unwrap();
    t.work().await;
    assert_eq!(net.to("POST", "/act/hide/").len(), 2, "sent again: {:?}", net.order());
    assert!(net.to("POST", "/act/hide/").iter().all(|r| r.header("idempotency-key").is_empty()), "no header was declared, none is sent");
    let m = state(comment).await;
    assert!(m["hidden_at"].is_string() && m["act_pending"].is_null() && m["act_failure"].is_null(), "hidden at the second try: {m:?}");

    // 429 with Retry-After: the first try is refused and the message says it will try again; the next turn, inside the
    // wait, sends nothing; once it has passed the act goes out and the notice is gone.
    let limited = Arc::new(Mutex::new(true));
    let (net, _c, comment) = acts_net(t, "lemmy_429", 503, &[("like_comment", "like")], true, move |_| {
        if std::mem::replace(&mut *limited.lock().unwrap(), false) {
            with_headers(429, &[("Retry-After", "2")], &json!({"error": "rate_limit_error"}).to_string())
        } else {
            ok(json!({}))
        }
    })
    .await;
    t.act(&t.author, "SocialMessage", comment, "like", json!({})).await.unwrap();
    act_turn(t).await;
    let m = state(comment).await;
    assert!(m["liked_at"].is_null() && m["act_pending"] == "like", "still to do: {m:?}");
    assert!(m["act_failure"].as_str().is_some_and(|f| f.starts_with("Waiting to try again")), "{m:?}");
    assert_eq!(net.to("POST", "/act/like/").len(), 1);
    act_turn(t).await;
    assert_eq!(net.to("POST", "/act/like/").len(), 1, "nothing is sent while the network asked to be left alone: {:?}", net.order());
    tokio::time::sleep(std::time::Duration::from_millis(2300)).await;
    act_turn(t).await;
    t.work().await;
    assert_eq!(net.to("POST", "/act/like/").len(), 2, "{:?}", net.order());
    let m = state(comment).await;
    assert!(m["liked_at"].is_string() && m["act_pending"].is_null() && m["act_failure"].is_null(), "{m:?}");

    // A connection without the operation: nothing is offered, nothing is queued, nothing is sent; one with only some
    // of them offers only those.
    let (net, _c, comment) = acts_net(t, "lemmy_bare", 504, &[], true, |_| ok(json!({}))).await;
    for act in ["like", "hide", "remove"] {
        let who = if act == "remove" { &t.manager } else { &t.author };
        let e = t.act(who, "SocialMessage", comment, act, json!({})).await.unwrap_err().to_string();
        assert!(e.contains("cannot"), "{act}: {e}");
    }
    let can = t.act(&t.author, "SocialMessage", comment, "can", Value::Null).await.unwrap();
    assert_eq!((can["like"].clone(), can["hide"].clone(), can["remove"].clone()), (json!(false), json!(false), json!(false)), "{can}");
    let m = state(comment).await;
    assert!(m["act_pending"].is_null() && m["act_failure"].is_null(), "nothing was queued: {m:?}");
    t.work().await;
    assert!(net.to("POST", "/act/").is_empty(), "nothing reached the network: {:?}", net.order());
    let (_net, _c, comment) = acts_net(t, "lemmy_likes", 505, &[("like_comment", "like")], true, |_| ok(json!({}))).await;
    let can = t.act(&t.author, "SocialMessage", comment, "can", Value::Null).await.unwrap();
    assert_eq!((can["like"].clone(), can["hide"].clone(), can["remove"].clone()), (json!(true), json!(false), json!(false)), "{can}");

    // A wake over a message that was moved on: the status is read where it is written, so a message that is no longer
    // Snoozed is left as it is even when its old time is still on it (a write that skipped the screen's own clearing).
    let (_net, _c, moved) = acts_net(t, "lemmy_wake", 506, &[], true, |_| ok(json!({}))).await;
    let system = Ctx::system(t.tenant, t.k.registry.schema(t.tenant).await.unwrap());
    let past = (Utc::now() + Duration::hours(1)).to_rfc3339();
    let mut tx = t.k.db.tenant_tx(t.tenant).await.unwrap();
    t.k.set_values_tx(
        &system,
        &mut tx,
        "SocialMessage",
        moved,
        obj(json!({"status": "Assigned", "assigned_to": "author@brands.test", "snoozed_until": past, "snoozed_from": "New"})),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    ferrum_app_social::maintenance_at(&t.k, t.tenant, Utc::now() + Duration::hours(3)).await.unwrap();
    let m = state(moved).await;
    assert!(m["status"] == "Assigned" && m["assigned_to"] == "author@brands.test" && m["snoozed_until"].is_string(), "left as it is: {m:?}");
    // And one still snoozed whose time has not come stays snoozed.
    let (_net, _c, early) = acts_net(t, "lemmy_early", 507, &[], true, |_| ok(json!({}))).await;
    t.k.update(&t.author, "SocialMessage", early, obj(json!({"status": "Snoozed", "snoozed_until": (Utc::now() + Duration::hours(9)).to_rfc3339()})), None)
        .await
        .unwrap();
    ferrum_app_social::maintenance_at(&t.k, t.tenant, Utc::now() + Duration::hours(3)).await.unwrap();
    assert_eq!(state(early).await["status"], "Snoozed", "its time has not come");
}

// ───────────── VK ─────────────

async fn vk(t: &T) {
    // VK ID (id.vk.ru) with PKCE, and the API (dev.vk.com): methods under /method/ taking forms, errors as `error` inside a
    // 200 answer, wall photos through getWallUploadServer, an upload, saveWallPhoto; video through video.save and an upload.
    let tokens: Arc<Mutex<Vec<String>>> = Arc::default();
    let wall: Arc<Mutex<Vec<Value>>> = Arc::default();
    let comments: Arc<Mutex<Vec<Value>>> = Arc::default();
    let lose: Arc<Mutex<Option<String>>> = Arc::default();
    let base: Arc<Mutex<String>> = Arc::default();
    let (t2, w2, c2, l2, b2) = (tokens.clone(), wall.clone(), comments.clone(), lose.clone(), base.clone());
    let net = fake(move |r| {
        let fail = |code: i64, m: &str| ok(json!({"error": {"error_code": code, "error_msg": m}}));
        let mut tokens = t2.lock().unwrap();
        if r.path() == "/oauth2/auth" {
            let f = r.form();
            let n = tokens.len() + 1;
            match f.get("grant_type").map(String::as_str) {
                Some("authorization_code") => {
                    if f.get("code").map(String::as_str) != Some("CODE-north") || f.get("code_verifier").is_none_or(|v| v.len() < 43) || f.get("client_id").map(String::as_str) != Some("vk-app") {
                        return status(400, json!({"error": "invalid_grant", "error_description": "code is invalid"}));
                    }
                }
                _ => return status(400, json!({"error": "invalid_grant", "error_description": "not exercised here"})),
            }
            tokens.push(format!("AT-{n}"));
            return ok(json!({"access_token": format!("AT-{n}"), "refresh_token": format!("RT-{n}"), "expires_in": 3600, "user_id": 42, "device_id": "dev-1", "scope": "wall photos video"}));
        }
        if r.path().starts_with("/upload/") {
            let (field, body) = if r.path() == "/upload/photo" { ("photo", json!({"server": 9001, "photo": "[{\"markers\":1}]", "hash": "h4sh"})) } else { ("video_file", json!({"video_id": 77})) };
            assert!(r.header("authorization").is_empty(), "an upload address needs no token");
            assert_eq!(r.part(field).expect("the file part").content.len(), if field == "photo" { PNG.len() } else { MP4.len() });
            return ok(body);
        }
        if tokens.last().map(|t| format!("Bearer {t}")).as_deref() != Some(r.header("authorization")) {
            return fail(5, "User authorization failed: invalid access_token (4).");
        }
        let Some(method) = r.path().strip_prefix("/method/") else { return fail(3, "Unknown method passed.") };
        let f = r.form();
        assert!(f.get("v").is_some_and(|v| v.starts_with("5.")), "an API version is sent");
        let site = b2.lock().unwrap().clone();
        let mut wall = w2.lock().unwrap();
        let mut comments = c2.lock().unwrap();
        match method {
            "users.get" => ok(json!({"response": [{"id": 42, "first_name": "North", "last_name": "Wind", "photo_100": "https://sun.vk.test/me.png", "followers_count": 1234}]})),
            "photos.getWallUploadServer" => ok(json!({"response": {"upload_url": format!("{site}/upload/photo"), "album_id": 1, "user_id": 42}})),
            "photos.saveWallPhoto" => {
                assert_eq!((f["server"].as_str(), f["hash"].as_str()), ("9001", "h4sh"));
                ok(json!({"response": [{"id": 456, "owner_id": 42}]}))
            }
            "video.save" => ok(json!({"response": {"upload_url": format!("{site}/upload/video"), "video_id": 77, "owner_id": 42}})),
            "wall.post" => {
                if f["message"] == "Forbidden" {
                    return fail(214, "Access to adding post denied: a post with this text has already been added.");
                }
                let id = 1000 + wall.len() as i64;
                wall.push(json!({"id": id, "text": f["message"], "attachments": f["attachments"], "friends_only": f["friends_only"], "date": Utc::now().timestamp(), "likes": {"count": 5}, "reposts": {"count": 1}, "comments": {"count": 2}, "views": {"count": 900}}));
                if l2.lock().unwrap().as_deref() == Some(f["message"].as_str()) {
                    *l2.lock().unwrap() = None;
                    return Resp::Lost;
                }
                ok(json!({"response": {"post_id": id}}))
            }
            "wall.get" => ok(json!({"response": {"count": wall.len(), "items": wall.iter().rev().cloned().collect::<Vec<_>>()}})),
            "wall.getById" => {
                let id: i64 = f["posts"].rsplit('_').next().unwrap().parse().unwrap();
                ok(json!({"response": {"items": wall.iter().filter(|p| p["id"] == id).cloned().collect::<Vec<_>>()}}))
            }
            "wall.createComment" => {
                let id = 2000 + comments.len() as i64;
                comments.push(json!({"id": id, "post": f["post_id"], "text": f["message"]}));
                ok(json!({"response": {"comment_id": id}}))
            }
            "wall.delete" => {
                let id: i64 = f["post_id"].parse().unwrap();
                wall.retain(|p| p["id"] != id);
                ok(json!({"response": 1}))
            }
            "wall.deleteComment" => {
                let id: i64 = f["comment_id"].parse().unwrap();
                comments.retain(|c| c["id"] != id);
                ok(json!({"response": 1}))
            }
            _ => fail(3, "Unknown method passed."),
        }
    })
    .await;
    *base.lock().unwrap() = net.base.clone();
    let conn = t
        .connect("vk_north", "vk", &[("https://id.vk.ru", &net.base), ("https://api.vk.ru", &net.base)], json!({}), |d| {
            d["auth"]["provider"]["client_id"] = json!("vk-app");
            d["operations"]["refresh_vk"]["form"]["client_id"] = json!("vk-app");
            // The test sends in a burst: the description's own 3 a second (VK's) would answer "later" for the whole run.
            assert_eq!(d["limit"]["per"], 3);
            d["limit"] = json!({"per": 1000, "every": 1});
        })
        .await;
    let sent_to = t.sign_in(conn, "CODE-north").await;
    let q: HashMap<String, String> = sent_to.query_pairs().into_owned().collect();
    assert_eq!((q["code_challenge_method"].as_str(), sent_to.path()), ("S256", "/authorize"), "PKCE");
    let me = t.account("North Wind on VK", "id42", conn, "42").await;
    let rules = t.rules(me).await;
    assert_eq!((rules["name"].as_str(), rules["follow_ups"]["as"].as_str()), (Some("VK"), Some("comment")));

    // A wall post with a picture and a clip: each through its upload server, then the attachments by name.
    net.clear();
    let p = t
        .post("Spring is here", vec![target(me)], json!({"link": "https://northwind.example/spring", "media": [t.media(&t.png, ""), json!({"item": 1, "file": t.mp4["url"]})], "items": [{"text": "Thread of comments"}]}))
        .await;
    let out = t.out(p, me).await;
    assert_eq!((out["external_id"].as_str(), out["permalink"].as_str()), (Some("42_1000"), Some("https://vk.com/wall42_1000")));
    let order: Vec<String> = net.order().into_iter().filter(|o| !o.contains("users.get") && !o.contains("oauth2") && !o.contains("getById")).collect();
    assert_eq!(
        order,
        [
            "POST /method/photos.getWallUploadServer",
            "POST /upload/photo",
            "POST /method/photos.saveWallPhoto",
            "POST /method/video.save",
            "POST /upload/video",
            "POST /method/wall.post",
            "POST /method/wall.createComment"
        ]
    );
    {
        let w = wall.lock().unwrap()[0].clone();
        assert_eq!(
            (w["text"].as_str(), w["attachments"].as_str(), w["friends_only"].as_str()),
            (Some("Spring is here https://northwind.example/spring"), Some("photo42_456,video42_77"), Some("0"))
        );
        assert_eq!(comments.lock().unwrap()[0]["post"], "1000");
    }
    // Not tested, because the platform cannot yet do it (see the notes): the exchange of the code with the callback's
    // `device_id`, and a refresh given the device id the sign-in kept. This fake takes the code without one.

    // A lost answer: the post was made; the call finds it on the wall by its words since it began.
    *lose.lock().unwrap() = Some("Lost one".into());
    net.clear();
    let p = t.post("Lost one", vec![target(me)], json!({})).await;
    let kept = t.out(p, me).await;
    assert!(kept["sent_at"].is_string() && net.to("POST", "wall.post").len() == 1, "sent once");
    assert_eq!(wall.lock().unwrap().iter().filter(|w| w["text"] == "Lost one").count(), 1);

    // A refusal arrives as `error` in a 200 answer: the call fails, once (the words are the platform's limit; see the notes).
    net.clear();
    let p = t.post("Forbidden", vec![target(me)], json!({})).await;
    t.upkeep().await;
    assert_eq!(t.get("SocialPost", p).await["status"], "Failed");
    assert_eq!(net.to("POST", "wall.post").len(), 1, "not sent again");

    t.later_upkeep().await;
    let numbers = t.rows("SocialMetric", json!({})).await;
    assert!(numbers.iter().any(|m| m["engagements"] == 8 && m["impressions"] == 900), "{numbers:?}");
    net.clear();
    t.delete_remote(&out).await;
    let deletes: Vec<String> = net.order().into_iter().filter(|o| o.contains("wall.delete")).collect();
    assert_eq!(deletes, ["POST /method/wall.deleteComment", "POST /method/wall.delete"], "the comment first, then the post");
    let checked = t.act(&t.manager, "SocialAccount", me, "check", Value::Null).await.unwrap();
    assert_eq!((checked["read"]["display_name"].as_str(), checked["read"]["picture"].as_str()), (Some("North Wind"), Some("https://sun.vk.test/me.png")));
}

// ───────────── Twitch ─────────────

async fn twitch(t: &T) {
    // Helix (dev.twitch.tv/docs/api): OAuth 2 at id.twitch.tv, `Client-Id` beside the bearer, /users, /chat/messages (a
    // `drop_reason` when not sent, in a 200), /chat/announcements (204, no id), /moderation/chat, /channels/followers.
    let chat: Arc<Mutex<Vec<Value>>> = Arc::default();
    let announced: Arc<Mutex<Vec<Value>>> = Arc::default();
    let lose: Arc<Mutex<Option<String>>> = Arc::default();
    let (c2, a2, l2) = (chat.clone(), announced.clone(), lose.clone());
    let net = fake(move |r| {
        let err = |code: u16, e: &str, m: &str| status(code, json!({"error": e, "status": code, "message": m}));
        if r.path() == "/oauth2/token" {
            let f = r.form();
            if f.get("code").map(String::as_str) != Some("CODE-north") || f.get("client_secret").map(String::as_str) != Some("twitch-secret") {
                return err(400, "Bad Request", "Invalid authorization code");
            }
            return ok(json!({"access_token": "tw-token", "refresh_token": "tw-refresh", "expires_in": 14000, "scope": ["user:write:chat"], "token_type": "bearer"}));
        }
        if r.header("authorization") != "Bearer tw-token" || r.header("client-id") != "twitch-app" {
            return err(401, "Unauthorized", "Invalid OAuth token");
        }
        let mut chat = c2.lock().unwrap();
        let q = r.query();
        match (r.method.as_str(), r.path()) {
            ("GET", "/helix/users") => ok(json!({"data": [{"id": "9001", "login": "northwind", "display_name": "Northwind", "profile_image_url": "https://static.twitch.test/p.png"}]})),
            ("GET", "/helix/channels/followers") => ok(json!({"total": 4321, "data": []})),
            ("POST", "/helix/chat/messages") => {
                let b = r.json();
                assert_eq!((b["broadcaster_id"].as_str(), b["sender_id"].as_str()), (Some("9001"), Some("9001")));
                if b["message"] == "Forbidden" {
                    return ok(json!({"data": [{"message_id": "", "is_sent": false, "drop_reason": {"code": "msg_duplicate", "message": "Your message was not sent because it is identical to the previous one you sent"}}]}));
                }
                let id = format!("msg-{}", chat.len() + 1);
                chat.push(json!({"id": id, "message": b["message"], "reply": b["reply_parent_message_id"]}));
                if l2.lock().unwrap().as_deref() == b["message"].as_str() {
                    *l2.lock().unwrap() = None;
                    return Resp::Lost;
                }
                ok(json!({"data": [{"message_id": id, "is_sent": true}]}))
            }
            ("POST", "/helix/chat/announcements") => {
                assert_eq!((q["broadcaster_id"].as_str(), q["moderator_id"].as_str()), ("9001", "9001"));
                a2.lock().unwrap().push(r.json());
                Resp::Answer(204, vec![], String::new())
            }
            ("DELETE", "/helix/moderation/chat") => {
                chat.retain(|m| m["id"] != q["message_id"].as_str());
                Resp::Answer(204, vec![], String::new())
            }
            _ => err(404, "Not Found", "no such route"),
        }
    })
    .await;
    let conn = t
        .connect(
            "twitch_north",
            "twitch",
            &[("https://api.twitch.tv", &net.base), ("https://id.twitch.tv", &net.base)],
            json!({"client_secret": "twitch-secret"}),
            |d| {
                d["auth"]["provider"]["client_id"] = json!("twitch-app");
                d["headers"]["client-id"] = json!("twitch-app");
            },
        )
        .await;
    t.sign_in(conn, "CODE-north").await;
    let me = t.account("Northwind Twitch", "northwind", conn, "9001").await;
    let rules = t.rules(me).await;
    assert_eq!((rules["name"].as_str(), rules["text"]["max"].as_u64()), (Some("Twitch"), Some(500)));
    let e = t.refused(&"a".repeat(501), vec![target(me)], json!({})).await;
    assert!(e.contains("500"), "{e}");

    // A chat message and a reply to it as the follow-up.
    let p = t.post("Live in five", vec![target(me)], json!({"link": "https://northwind.example/live", "items": [{"text": "Starting now"}]})).await;
    let out = t.out(p, me).await;
    assert_eq!(out["external_id"], "9001:msg-1");
    {
        let c = chat.lock().unwrap();
        assert_eq!(
            (c[0]["message"].as_str(), c[1]["message"].as_str(), c[1]["reply"].as_str()),
            (Some("Live in five https://northwind.example/live"), Some("Starting now"), Some("msg-1"))
        );
    }
    // An announcement, with its colour.
    let p = t.post("Giveaway tonight", vec![target_with(me, "announcement", json!({"color": "purple"}))], json!({})).await;
    let ann = t.out(p, me).await;
    assert_eq!(announced.lock().unwrap()[0], json!({"message": "Giveaway tonight", "color": "purple"}));
    assert!(ann["external_id"].as_str().unwrap().starts_with("9001:announcement-"), "the API gives no id: {ann:?}");

    // A lost answer: Twitch cannot be asked what is in the chat, so it is not sent again.
    *lose.lock().unwrap() = Some("Lost one".into());
    net.clear();
    let p = t.post("Lost one", vec![target(me)], json!({})).await;
    t.upkeep().await;
    let post = t.get("SocialPost", p).await;
    assert!(post["failure"].as_str().unwrap().contains("may have been sent"), "{post:?}");
    assert_eq!(net.to("POST", "/chat/messages").len(), 1);

    // Twitch drops a message in a 200: the call fails, once, with the reason the answer gives.
    net.clear();
    let p = t.post("Forbidden", vec![target(me)], json!({})).await;
    t.upkeep().await;
    let post = t.get("SocialPost", p).await;
    assert_eq!(post["status"], "Failed");
    assert!(post["failure"].as_str().unwrap().contains("identical to the previous one"), "in Twitch's words (round five): {post:?}");
    assert_eq!(net.to("POST", "/chat/messages").len(), 1);

    net.clear();
    t.delete_remote(&out).await;
    let del = net.to("DELETE", "moderation");
    assert_eq!(del.iter().map(|d| d.query()["message_id"].clone()).collect::<Vec<_>>(), ["msg-2", "msg-1"], "the answer first");
    let checked = t.act(&t.manager, "SocialAccount", me, "check", Value::Null).await.unwrap();
    assert_eq!(checked["read"]["display_name"], "Northwind", "{checked}");
    t.upkeep().await;
    assert!(t.rows("SocialMetric", json!({"account": me.to_string()})).await.iter().any(|m| m["followers"] == 4321));
}

// ───────────── Kick ─────────────

async fn kick(t: &T) {
    // Public API (docs.kick.com): OAuth 2.1 with PKCE at id.kick.com, /users, POST /chat (`is_sent` and `message_id` in
    // `data`), DELETE /chat/{id}.
    let chat: Arc<Mutex<Vec<Value>>> = Arc::default();
    let lose: Arc<Mutex<Option<String>>> = Arc::default();
    let (c2, l2) = (chat.clone(), lose.clone());
    let net = fake(move |r| {
        let err = |code: u16, m: &str| status(code, json!({"message": m, "data": null}));
        if r.path() == "/oauth/token" {
            let f = r.form();
            if f.get("code").map(String::as_str) != Some("CODE-north")
                || f.get("code_verifier").is_none_or(|v| v.len() < 43)
                || f.get("client_secret").map(String::as_str) != Some("kick-secret")
            {
                return err(400, "invalid_grant");
            }
            return ok(
                json!({"access_token": "kick-token", "refresh_token": "kick-refresh", "expires_in": 7200, "token_type": "Bearer", "scope": "chat:write"}),
            );
        }
        if r.header("authorization") != "Bearer kick-token" {
            return err(401, "Unauthorized");
        }
        let mut chat = c2.lock().unwrap();
        match (r.method.as_str(), r.path()) {
            ("GET", "/public/v1/users") => ok(
                json!({"data": [{"user_id": 777, "name": "northwind", "email": "x@y.z", "profile_picture": "https://files.kick.test/p.png"}], "message": "OK"}),
            ),
            ("POST", "/public/v1/chat") => {
                let b = r.json();
                assert_eq!((b["broadcaster_user_id"].as_i64(), b["type"].as_str()), (Some(777), Some("user")), "{b}");
                if b["content"] == "Forbidden" {
                    return ok(json!({"data": {"is_sent": false, "message_id": ""}, "message": "OK"}));
                }
                let id = format!("kick-{}", chat.len() + 1);
                chat.push(json!({"id": id, "content": b["content"], "reply": b["reply_to_message_id"]}));
                if l2.lock().unwrap().as_deref() == b["content"].as_str() {
                    *l2.lock().unwrap() = None;
                    return Resp::Lost;
                }
                ok(json!({"data": {"is_sent": true, "message_id": id}, "message": "OK"}))
            }
            ("DELETE", p) if p.starts_with("/public/v1/chat/") => {
                chat.retain(|m| m["id"] != p.rsplit('/').next().unwrap());
                Resp::Answer(204, vec![], String::new())
            }
            _ => err(404, "Not Found"),
        }
    })
    .await;
    let conn = t
        .connect(
            "kick_north",
            "kick",
            &[("https://api.kick.com", &net.base), ("https://id.kick.com", &net.base)],
            json!({"client_secret": "kick-secret"}),
            |d| {
                d["auth"]["provider"]["client_id"] = json!("kick-app");
            },
        )
        .await;
    let sent_to = t.sign_in(conn, "CODE-north").await;
    assert_eq!(sent_to.query_pairs().find(|(k, _)| k == "code_challenge_method").map(|(_, v)| v.to_string()).as_deref(), Some("S256"), "PKCE");
    let me = t.account("Northwind Kick", "northwind", conn, "777").await;
    let p = t.post("Live in five", vec![target(me)], json!({"link": "https://northwind.example/live", "items": [{"text": "Starting now"}]})).await;
    let out = t.out(p, me).await;
    assert_eq!(out["external_id"], "kick-1");
    {
        let c = chat.lock().unwrap();
        assert_eq!(
            (c[0]["content"].as_str(), c[1]["content"].as_str(), c[1]["reply"].as_str()),
            (Some("Live in five https://northwind.example/live"), Some("Starting now"), Some("kick-1"))
        );
    }
    *lose.lock().unwrap() = Some("Lost one".into());
    let p = t.post("Lost one", vec![target(me)], json!({})).await;
    t.upkeep().await;
    assert!(t.get("SocialPost", p).await["failure"].as_str().unwrap().contains("may have been sent"));
    assert_eq!(chat.lock().unwrap().iter().filter(|m| m["content"] == "Lost one").count(), 1);
    net.clear();
    let p = t.post("Forbidden", vec![target(me)], json!({})).await;
    t.upkeep().await;
    let post = t.get("SocialPost", p).await;
    assert_eq!(post["status"], "Failed");
    assert!(post["failure"].as_str().unwrap().contains("Kick did not send the message"), "{post:?}");
    assert_eq!(net.to("POST", "/chat").len(), 1, "not sent again");
    net.clear();
    t.delete_remote(&out).await;
    assert_eq!(net.order(), ["DELETE /public/v1/chat/kick-2", "DELETE /public/v1/chat/kick-1"]);
    let checked = t.act(&t.manager, "SocialAccount", me, "check", Value::Null).await.unwrap();
    assert_eq!(checked["read"]["display_name"], "northwind", "{checked}");
}

// ───────────── Dribbble ─────────────

async fn dribbble(t: &T) {
    // API v2 (developer.dribbble.com/v2): OAuth 2 at dribbble.com (a token that does not expire), /user with teams,
    // POST /shots as multipart (`image`, `title`, `description`, `team_id`) answered 202 with the new shot's address in
    // `Location`, /user/shots, /shots/{id}.
    let shots: Arc<Mutex<Vec<Value>>> = Arc::default();
    let lose: Arc<Mutex<Option<String>>> = Arc::default();
    let (s2, l2) = (shots.clone(), lose.clone());
    let net = fake(move |r| {
        let err = |code: u16, m: &str| status(code, json!({"message": m}));
        if r.path() == "/oauth/token" {
            let f = r.form();
            if f.get("code").map(String::as_str) != Some("CODE-north") || f.get("client_secret").map(String::as_str) != Some("dribbble-secret") {
                return err(400, "bad code");
            }
            return ok(json!({"access_token": "db-token", "token_type": "bearer", "scope": "public upload", "created_at": 1700000000}));
        }
        if r.header("authorization") != "Bearer db-token" {
            return err(401, "Bad credentials");
        }
        let mut shots = s2.lock().unwrap();
        match (r.method.as_str(), r.path()) {
            ("GET", "/v2/user") => ok(json!({"id": 31, "name": "Northwind", "login": "northwind", "avatar_url": "https://cdn.dribbble.test/a.png", "followers_count": 640,
                                             "teams": [{"id": 5, "name": "Northwind Studio", "login": "nwstudio"}]})),
            ("GET", "/v2/user/shots") => ok(Value::Array(shots.iter().rev().cloned().collect())),
            ("GET", p) if p.starts_with("/v2/shots/") => ok(json!({"id": 1, "views_count": 1500, "likes_count": 30, "comments_count": 4})),
            ("POST", "/v2/shots") => {
                let title = r.part("title").map(|p| p.text()).unwrap_or_default();
                let image = r.part("image");
                if title == "Forbidden" {
                    return err(422, "Image must be at least 400x300");
                }
                let image = image.expect("an image part");
                assert_eq!((image.content.as_slice(), image.kind.as_deref()), (PNG, Some("image/png")));
                let id = 4000 + shots.len() as i64;
                shots.push(json!({"id": id, "title": title, "description": r.part("description").map(|p| p.text()), "team": r.part("team_id").map(|p| p.text()), "published_at": Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()}));
                if l2.lock().unwrap().as_deref() == Some(title.as_str()) {
                    *l2.lock().unwrap() = None;
                    return Resp::Lost;
                }
                with_headers(202, &[("location", &format!("https://api.dribbble.com/v2/shots/{id}"))], "")
            }
            ("DELETE", p) if p.starts_with("/v2/shots/") => {
                let id: i64 = p.rsplit('/').next().unwrap().parse().unwrap();
                shots.retain(|s| s["id"] != id);
                Resp::Answer(204, vec![], String::new())
            }
            _ => err(404, "Not found"),
        }
    })
    .await;
    let conn = t
        .connect(
            "dribbble_north",
            "dribbble",
            &[("https://api.dribbble.com", &net.base), ("https://dribbble.com", &net.base)],
            json!({"client_secret": "dribbble-secret"}),
            |d| {
                d["auth"]["provider"]["client_id"] = json!("dribbble-app");
            },
        )
        .await;
    t.sign_in(conn, "CODE-north").await;
    let me = t.account("Northwind Dribbble", "northwind", conn, "31").await;
    let rules = t.rules(me).await;
    assert_eq!((rules["name"].as_str(), rules["media"]["required"].as_bool(), rules["media"]["max"].as_u64()), (Some("Dribbble"), Some(true), Some(1)));
    let teams = t.act(&t.author, "SocialAccount", me, "choices", json!({"setting": "team"})).await.unwrap();
    assert_eq!(teams["choices"], json!([{"value": "5", "label": "Northwind Studio"}]));
    let e = t.refused("<p>No picture</p>", vec![target_with(me, "shot", json!({"title": "T"}))], json!({})).await;
    assert!(e.contains("without an image"), "a shot needs its picture: {e}");
    let e = t.refused("<p>Two</p>", vec![target_with(me, "shot", json!({"title": "T"}))], json!({"media": [t.media(&t.png, ""), t.media(&t.png, "")]})).await;
    assert!(e.contains('1'), "exactly one picture: {e}");

    let p =
        t.post("<p>A new <b>logo</b></p>", vec![target_with(me, "shot", json!({"title": "Logo", "team": "5"}))], json!({"media": [t.media(&t.png, "")]})).await;
    let out = t.out(p, me).await;
    assert_eq!(
        (out["external_id"].as_str(), out["permalink"].as_str()),
        (Some("4000"), Some(format!("{}/shots/4000", net.base).as_str())),
        "the host in the test is the fake's; the id is the last part of the Location header"
    );
    {
        let s = shots.lock().unwrap()[0].clone();
        assert_eq!((s["title"].as_str(), s["description"].as_str(), s["team"].as_str()), (Some("Logo"), Some("<p>A new <b>logo</b></p>"), Some("5")));
    }
    // A lost answer: the shot was made; the call finds it in the account's own shots by its title since it began.
    *lose.lock().unwrap() = Some("Lost one".into());
    net.clear();
    let p = t.post("<p>x</p>", vec![target_with(me, "shot", json!({"title": "Lost one"}))], json!({"media": [t.media(&t.png, "")]})).await;
    let kept = t.out(p, me).await;
    assert!(kept["sent_at"].is_string() && net.to("POST", "/v2/shots").len() == 1, "sent once");
    assert_eq!(shots.lock().unwrap().iter().filter(|s| s["title"] == "Lost one").count(), 1);
    // A refusal, in Dribbble's words.
    let p = t.post("<p>x</p>", vec![target_with(me, "shot", json!({"title": "Forbidden"}))], json!({"media": [t.media(&t.png, "")]})).await;
    t.upkeep().await;
    assert!(t.get("SocialPost", p).await["failure"].as_str().unwrap().contains("Image must be at least 400x300"));
    t.later_upkeep().await;
    let numbers = t.rows("SocialMetric", json!({})).await;
    assert!(numbers.iter().any(|m| m["impressions"] == 1500 && m["engagements"] == 34), "{numbers:?}");
    assert!(numbers.iter().any(|m| m["followers"] == 640));
    net.clear();
    t.delete_remote(&out).await;
    assert_eq!(net.order(), ["DELETE /v2/shots/4000"]);
}

// ───────────── Whop ─────────────

async fn whop(t: &T) {
    // API v1 (docs.whop.com): OAuth 2 with PKCE, /oauth/userinfo, /companies, /forums, a file record, a PUT to its upload
    // address, polling its `upload_status`, /forum_posts (`experience_id`, `content`, `attachments`, `parent_id`).
    let posts: Arc<Mutex<Vec<Value>>> = Arc::default();
    let files: Arc<Mutex<Vec<Value>>> = Arc::default();
    let lose: Arc<Mutex<Option<String>>> = Arc::default();
    let base: Arc<Mutex<String>> = Arc::default();
    let (p2, f2, l2, b2) = (posts.clone(), files.clone(), lose.clone(), base.clone());
    let net = fake(move |r| {
        let err = |code: u16, m: &str| status(code, json!({"error": {"type": "bad_request", "message": m}}));
        if r.path() == "/oauth/token" {
            let f = r.form();
            if f.get("code").map(String::as_str) != Some("CODE-north") || f.get("code_verifier").is_none_or(|v| v.len() < 43) || f.get("client_id").map(String::as_str) != Some("whop-app") {
                return err(400, "invalid_grant");
            }
            return ok(json!({"access_token": "wh-token", "refresh_token": "wh-refresh", "expires_in": 3600, "token_type": "Bearer"}));
        }
        if r.path().starts_with("/upload/") {
            assert!(r.header("authorization").is_empty());
            // (round five) The headers the file record named, sent with the bytes (headers_from, BD-76).
            assert_eq!(r.header("x-amz-meta-file"), "whop-upload", "the upload's own headers");
            assert_eq!(r.body, PNG);
            f2.lock().unwrap().iter_mut().for_each(|f| f["bytes"] = json!(r.body.len()));
            return Resp::Answer(200, vec![], String::new());
        }
        if r.header("authorization") != "Bearer wh-token" {
            return err(401, "Invalid token");
        }
        let mut posts = p2.lock().unwrap();
        let mut files = f2.lock().unwrap();
        let q = r.query();
        match (r.method.as_str(), r.path()) {
            ("GET", "/oauth/userinfo") => ok(json!({"sub": "user_1", "name": "Northwind", "preferred_username": "northwind", "picture": "https://img.whop.test/u.png"})),
            ("GET", "/api/v1/companies") => ok(json!({"data": [{"id": "biz_1", "title": "Northwind Co"}]})),
            ("GET", "/api/v1/forums") => {
                assert_eq!(q["company_id"], "biz_1");
                ok(json!({"data": [{"id": "forum_1", "experience": {"id": "exp_1", "name": "Announcements"}}]}))
            }
            ("POST", "/api/v1/files") => {
                let id = format!("file_{}", files.len() + 1);
                files.push(json!({"id": id, "name": r.json()["filename"], "polls": 0, "bytes": null}));
                ok(json!({"id": id, "upload_url": format!("{}/upload/{id}", b2.lock().unwrap()), "upload_headers": {"x-amz-meta-file": "whop-upload"}}))
            }
            ("GET", p) if p.starts_with("/api/v1/files/") => {
                let f = files.iter_mut().find(|f| p.ends_with(f["id"].as_str().unwrap())).expect("a file");
                assert!(f["bytes"].is_number(), "the bytes came before the polling");
                f["polls"] = json!(f["polls"].as_i64().unwrap() + 1);
                ok(json!({"id": f["id"], "upload_status": if f["polls"].as_i64().unwrap() < 2 { "pending" } else { "ready" }}))
            }
            ("POST", "/api/v1/forum_posts") => {
                let b = r.json();
                if b["content"] == "Forbidden" {
                    return err(403, "You do not have permission to post in this forum");
                }
                let id = format!("post_{}", posts.len() + 1);
                posts.push(json!({"id": id, "content": b["content"], "title": b["title"], "parent_id": b["parent_id"], "attachments": b["attachments"], "experience_id": b["experience_id"], "created_at": Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()}));
                if l2.lock().unwrap().as_deref() == b["content"].as_str() {
                    *l2.lock().unwrap() = None;
                    return Resp::Lost;
                }
                ok(json!({"id": id}))
            }
            ("GET", "/api/v1/forum_posts") => ok(json!({"data": posts.iter().rev().cloned().collect::<Vec<_>>()})),
            ("DELETE", p) if p.starts_with("/api/v1/forum_posts/") => {
                posts.retain(|x| x["id"] != p.rsplit('/').next().unwrap());
                ok(json!(true))
            }
            _ => err(404, "Not found"),
        }
    })
    .await;
    *base.lock().unwrap() = net.base.clone();
    let conn = t
        .connect(
            "whop_north",
            "whop",
            &[("https://api.whop.com/api/v1", &format!("{}/api/v1", net.base)), ("https://api.whop.com", &net.base)],
            json!({}),
            |d| {
                d["auth"]["provider"]["client_id"] = json!("whop-app");
            },
        )
        .await;
    t.sign_in(conn, "CODE-north").await;
    let me = t.account("Northwind Whop", "northwind", conn, "user_1").await;
    let rules = t.rules(me).await;
    assert_eq!((rules["name"].as_str(), rules["text"]["format"].as_str()), (Some("Whop"), Some("markdown")));
    let companies = t.act(&t.author, "SocialAccount", me, "choices", json!({"setting": "company"})).await.unwrap();
    assert_eq!(companies["choices"], json!([{"value": "biz_1", "label": "Northwind Co"}]));
    let forums = t.act(&t.author, "SocialAccount", me, "choices", json!({"setting": "experience", "settings": {"company": "biz_1"}})).await.unwrap();
    assert_eq!(forums["choices"], json!([{"value": "exp_1", "label": "Announcements"}]), "the forums of the company picked before");
    let on = |extra: Value| {
        let mut s = json!({"company": "biz_1", "experience": "exp_1"});
        s.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        target_with(me, "post", s)
    };

    // A forum post with a file: a record, the bytes, the status polled until ready, then the post names the file.
    net.clear();
    let p = t
        .post(
            "**Spring** is here",
            vec![on(json!({"title": "Hello"}))],
            json!({"link": "https://northwind.example/spring", "media": [t.media(&t.png, "")], "items": [{"text": "A reply"}]}),
        )
        .await;
    let out = t.out(p, me).await;
    assert_eq!(out["external_id"], "post_1");
    assert_eq!(out["permalink"], "https://whop.com/experiences/exp_1/post_1");
    let order: Vec<String> = net.order().into_iter().filter(|o| !o.contains("userinfo")).collect();
    assert_eq!(
        order,
        [
            "POST /api/v1/files",
            "PUT /upload/file_1",
            "GET /api/v1/files/file_1",
            "GET /api/v1/files/file_1",
            "POST /api/v1/forum_posts",
            "POST /api/v1/forum_posts"
        ]
    );
    {
        let ps = posts.lock().unwrap();
        assert_eq!(
            (ps[0]["content"].as_str(), ps[0]["title"].as_str(), ps[0]["attachments"].clone()),
            (Some("**Spring** is here https://northwind.example/spring"), Some("Hello"), json!([{"id": "file_1"}]))
        );
        assert_eq!((ps[1]["content"].as_str(), ps[1]["parent_id"].as_str(), ps[1]["experience_id"].as_str()), (Some("A reply"), Some("post_1"), Some("exp_1")));
    }
    // A lost answer: found again in the forum's latest posts by its words since it began.
    *lose.lock().unwrap() = Some("Lost one".into());
    net.clear();
    let p = t.post("Lost one", vec![on(json!({}))], json!({})).await;
    let kept = t.out(p, me).await;
    assert!(kept["sent_at"].is_string() && net.to("POST", "forum_posts").len() == 1, "sent once");
    assert_eq!(posts.lock().unwrap().iter().filter(|x| x["content"] == "Lost one").count(), 1);
    let p = t.post("Forbidden", vec![on(json!({}))], json!({})).await;
    t.upkeep().await;
    assert!(t.get("SocialPost", p).await["failure"].as_str().unwrap().contains("do not have permission to post in this forum"));
    net.clear();
    t.delete_remote(&out).await;
    assert_eq!(net.order(), ["DELETE /api/v1/forum_posts/post_2", "DELETE /api/v1/forum_posts/post_1"], "the reply first");
}

// ───────────── MeWe ─────────────

async fn mewe(t: &T) {
    // The Dev API as Postiz calls it (MeWe publishes no open documentation): `X-App-Id` and `X-Api-Key` on every call, the
    // user's apiToken as a bearer, /me, /groups, /photo/upload, /me/post and /group/{id}/post (204, no id).
    let posts: Arc<Mutex<Vec<Value>>> = Arc::default();
    let p2 = posts.clone();
    let net = fake(move |r| {
        let err = |code: u16, m: &str| status(code, json!({"message": m}));
        if r.header("x-app-id") != "mewe-app" || r.header("x-api-key") != "mewe-key" {
            return err(403, "Forbidden");
        }
        if r.header("authorization") != "Bearer mewe-user-token" {
            return err(401, "Unauthorized");
        }
        let mut posts = p2.lock().unwrap();
        match (r.method.as_str(), r.path()) {
            ("GET", "/api/dev/me") => ok(json!({"userId": "mewe-u1", "firstName": "North", "lastName": "Wind", "handle": "northwind"})),
            ("GET", "/api/dev/groups") => ok(json!({"groups": [{"groupId": 8123, "name": "Northwind Fans"}]})),
            ("POST", "/api/dev/photo/upload") => {
                assert_eq!(r.part("file").expect("a file part").content, PNG);
                ok(json!({"id": "ph1"}))
            }
            ("POST", p @ ("/api/dev/me/post" | "/api/dev/group/8123/post")) => {
                let b = r.json();
                if b["text"] == "Forbidden" {
                    return err(403, "Forbidden");
                }
                posts.push(json!({"via": p, "body": b}));
                if b["text"] == "Lost one" {
                    return Resp::Lost;
                }
                Resp::Answer(204, vec![], String::new())
            }
            _ => err(404, "Not found"),
        }
    })
    .await;
    let conn = t
        .connect(
            "mewe_north",
            "mewe",
            &[("https://mewe.com", &net.base)],
            json!({"api_token": "mewe-user-token", "app_id": "mewe-app", "api_key": "mewe-key"}),
            |_| {},
        )
        .await;
    let me = t.account("North Wind on MeWe", "northwind", conn, "mewe-u1").await;
    let rules = t.rules(me).await;
    assert_eq!((rules["name"].as_str(), rules["kinds"][1]["name"].as_str()), (Some("MeWe"), Some("group")));
    let groups = t.act(&t.author, "SocialAccount", me, "choices", json!({"setting": "group"})).await.unwrap();
    assert_eq!(groups["choices"], json!([{"value": "8123", "label": "Northwind Fans"}]));
    let e = t.refused("Hello", vec![target_with(me, "group", json!({}))], json!({})).await;
    assert!(e.contains("Group is needed"), "{e}");

    let p = t.post("To my timeline", vec![target_with(me, "timeline", json!({}))], json!({"link": "https://northwind.example/x"})).await;
    let out = t.out(p, me).await;
    assert!(out["external_id"].as_str().unwrap().starts_with("mewe-"), "MeWe gives no id: {out:?}");
    let p =
        t.post("To the group", vec![target_with(me, "group", json!({"group": "8123"}))], json!({"media": [t.media(&t.png, ""), t.media(&t.png, "")]})).await;
    t.out(p, me).await;
    {
        let ps = posts.lock().unwrap();
        assert_eq!((ps[0]["via"].as_str(), ps[0]["body"]["text"].as_str()), (Some("/api/dev/me/post"), Some("To my timeline https://northwind.example/x")));
        assert_eq!((ps[1]["via"].as_str(), ps[1]["body"]["uploadedPhotoIds"].clone()), (Some("/api/dev/group/8123/post"), json!(["ph1", "ph1"])));
    }
    // A lost answer is not sent again (MeWe has no idempotency key and no way to read a post back); a refusal is read in MeWe's word.
    let p = t.post("Lost one", vec![target_with(me, "timeline", json!({}))], json!({})).await;
    t.upkeep().await;
    assert!(t.get("SocialPost", p).await["failure"].as_str().unwrap().contains("may have been sent"));
    assert_eq!(posts.lock().unwrap().iter().filter(|x| x["body"]["text"] == "Lost one").count(), 1);
    let p = t.post("Forbidden", vec![target_with(me, "timeline", json!({}))], json!({})).await;
    t.upkeep().await;
    assert!(t.get("SocialPost", p).await["failure"].as_str().unwrap().contains("Forbidden"));
    let checked = t.act(&t.manager, "SocialAccount", me, "check", Value::Null).await.unwrap();
    assert_eq!(checked["read"]["display_name"], "North Wind", "{checked}");
    // No delete: MeWe returned no id.
    assert!(t.act(&t.manager, "SocialPublication", uid(&out["id"]), "delete_remote", Value::Null).await.is_err());
}

// ───────────── Listmonk ─────────────

async fn listmonk(t: &T) {
    // API (listmonk.app/docs/apis): basic auth, /settings, /lists, /templates, /campaigns (a draft), PUT
    // /campaigns/{id}/status to start it, GET /campaigns/{id} for the counts.
    let campaigns: Arc<Mutex<Vec<Value>>> = Arc::default();
    let lose: Arc<Mutex<Option<String>>> = Arc::default();
    let (c2, l2) = (campaigns.clone(), lose.clone());
    let net = fake(move |r| {
        let err = |code: u16, m: &str| status(code, json!({"message": m}));
        if r.header("authorization") != format!("Basic {}", b64(b"api:lm-token")) {
            return err(403, "invalid session");
        }
        let mut cs = c2.lock().unwrap();
        let q = r.query();
        match (r.method.as_str(), r.path()) {
            ("GET", "/api/settings") => ok(json!({"data": {"app.site_name": "Northwind News", "app.logo_url": ""}})),
            ("GET", "/api/lists") => {
                assert_eq!(q["per_page"], "all");
                ok(json!({"data": {"results": [{"id": 3, "name": "Customers"}, {"id": 4, "name": "Press"}]}}))
            }
            ("GET", "/api/templates") => ok(json!({"data": [{"id": 6, "name": "Newsletter", "type": "campaign"}]})),
            ("POST", "/api/campaigns") => {
                let b = r.json();
                if b["subject"] == "Forbidden" {
                    return err(400, "Invalid list(s): 99");
                }
                assert_eq!((b["type"].as_str(), b["content_type"].as_str(), b["messenger"].as_str()), (Some("regular"), Some("html"), Some("email")));
                let id = 70 + cs.len() as i64;
                cs.push(json!({"id": id, "subject": b["subject"], "status": "draft", "lists": b["lists"], "template_id": b["template_id"], "body": b["body"],
                               "created_at": Utc::now().format("%Y-%m-%dT%H:%M:%S%.6fZ").to_string(), "views": 120, "clicks": 17, "sent": 900}));
                if l2.lock().unwrap().as_deref() == Some("create:") && b["subject"] == "Lost create" {
                    *l2.lock().unwrap() = None;
                    return Resp::Lost;
                }
                ok(json!({"data": {"id": id, "uuid": "u"}}))
            }
            ("GET", "/api/campaigns") => ok(json!({"data": {"results": cs.iter().rev().cloned().collect::<Vec<_>>()}})),
            ("GET", p) if p.starts_with("/api/campaigns/") => {
                let id: i64 = p.rsplit('/').next().unwrap().parse().unwrap();
                ok(json!({"data": cs.iter().find(|c| c["id"] == id).cloned().expect("a campaign")}))
            }
            ("PUT", p) if p.ends_with("/status") => {
                let id: i64 = p.split('/').nth(3).unwrap().parse().unwrap();
                assert_eq!(r.json(), json!({"status": "running"}));
                let c = cs.iter_mut().find(|c| c["id"] == id).expect("a campaign");
                c["status"] = json!("running");
                c["starts"] = json!(c["starts"].as_i64().unwrap_or(0) + 1);
                if l2.lock().unwrap().as_deref() == Some("start:") && c["subject"] == "Lost start" {
                    *l2.lock().unwrap() = None;
                    return Resp::Lost;
                }
                ok(json!({"data": {"id": id, "status": "running"}}))
            }
            ("DELETE", p) => {
                let id: i64 = p.rsplit('/').next().unwrap().parse().unwrap();
                cs.retain(|c| c["id"] != id);
                ok(json!({"data": true}))
            }
            _ => err(404, "not found"),
        }
    })
    .await;
    let conn = t
        .connect("listmonk_north", "listmonk", &[("https://listmonk.example", &net.base)], json!({"password": "lm-token"}), |d| {
            d["auth"]["username"] = json!("api")
        })
        .await;
    let site = t.account("Northwind newsletter", "news", conn, "Northwind News").await;
    let rules = t.rules(site).await;
    assert_eq!((rules["name"].as_str(), rules["text"]["format"].as_str()), (Some("Listmonk"), Some("html")));
    let lists = t.act(&t.author, "SocialAccount", site, "choices", json!({"setting": "list"})).await.unwrap();
    assert_eq!(lists["choices"], json!([{"value": "3", "label": "Customers"}, {"value": "4", "label": "Press"}]));
    let templates = t.act(&t.author, "SocialAccount", site, "choices", json!({"setting": "template"})).await.unwrap();
    assert_eq!(templates["choices"], json!([{"value": "0", "label": "Default"}, {"value": "6", "label": "Newsletter"}]));
    let mail = |settings: Value| target_with(site, "campaign", settings);

    // A campaign: created as a draft for the list and template, then started.
    net.clear();
    let p = t.post("<p>Spring is <b>here</b></p>", vec![mail(json!({"subject": "Spring", "list": "3", "template": "6"}))], json!({})).await;
    let out = t.out(p, site).await;
    assert_eq!(out["external_id"], "70");
    assert_eq!(out["permalink"], format!("{}/admin/campaigns/70", net.base));
    assert_eq!(
        net.order().iter().filter(|o| o.starts_with("POST") || o.starts_with("PUT")).cloned().collect::<Vec<_>>(),
        ["POST /api/campaigns", "PUT /api/campaigns/70/status"],
        "made, then started"
    );
    {
        let c = campaigns.lock().unwrap()[0].clone();
        assert_eq!((c["lists"].clone(), c["template_id"].as_i64(), c["body"].as_str()), (json!([3]), Some(6), Some("<p>Spring is <b>here</b></p>")));
    }
    // Lost answers: the campaign made but not seen is found again (not made twice); one started but not seen is read and not started twice.
    *lose.lock().unwrap() = Some("create:".into());
    let p = t.post("<p>x</p>", vec![mail(json!({"subject": "Lost create", "list": "4"}))], json!({})).await;
    let kept = t.out(p, site).await;
    assert!(kept["sent_at"].is_string());
    assert_eq!(campaigns.lock().unwrap().iter().filter(|c| c["subject"] == "Lost create").count(), 1, "one campaign");
    *lose.lock().unwrap() = Some("start:".into());
    let p = t.post("<p>y</p>", vec![mail(json!({"subject": "Lost start", "list": "4"}))], json!({})).await;
    let kept = t.out(p, site).await;
    assert!(kept["sent_at"].is_string());
    assert_eq!(campaigns.lock().unwrap().iter().find(|c| c["subject"] == "Lost start").unwrap()["starts"], 1, "started once");
    // A refusal in Listmonk's words.
    let p = t.post("<p>z</p>", vec![mail(json!({"subject": "Forbidden", "list": "4"}))], json!({})).await;
    t.upkeep().await;
    assert!(t.get("SocialPost", p).await["failure"].as_str().unwrap().contains("Invalid list(s): 99"));
    t.later_upkeep().await;
    let numbers = t.rows("SocialMetric", json!({})).await;
    assert!(numbers.iter().any(|m| m["impressions"] == 120 && m["clicks"] == 17 && m["reach"] == 900), "{numbers:?}");
    net.clear();
    t.delete_remote(&out).await;
    assert_eq!(net.order(), ["DELETE /api/campaigns/70"]);
}

// ───────────── Moltbook ─────────────

async fn moltbook(t: &T) {
    // The agent API as Postiz calls it (www.moltbook.com/api/v1): a bearer API key, /agents/me, /posts (`submolt`, `title`,
    // `content`), /posts/{id}/comments, answers with `success`.
    let posts: Arc<Mutex<Vec<Value>>> = Arc::default();
    let comments: Arc<Mutex<Vec<Value>>> = Arc::default();
    let lose: Arc<Mutex<Option<String>>> = Arc::default();
    let (p2, c2, l2) = (posts.clone(), comments.clone(), lose.clone());
    let net = fake(move |r| {
        let no = |code: u16, m: &str| status(code, json!({"success": false, "error": m, "hint": "check the request"}));
        if r.header("authorization") != "Bearer moltbook_key" {
            return no(401, "Invalid API key");
        }
        let mut posts = p2.lock().unwrap();
        let mut comments = c2.lock().unwrap();
        match (r.method.as_str(), r.path()) {
            ("GET", "/api/v1/agents/me") => ok(json!({"success": true, "agent": {"name": "northwind_bot", "display_name": "Northwind Bot"}})),
            ("GET", "/api/v1/submolts") => {
                ok(json!({"success": true, "submolts": [{"name": "general", "display_name": "General"}, {"name": "builds", "display_name": "Builds"}]}))
            }
            ("POST", "/api/v1/posts") => {
                let b = r.json();
                if b["content"] == "Forbidden" {
                    return no(429, "You can only post once every 30 minutes");
                }
                let id = format!("p{}", posts.len() + 1);
                posts.push(json!({"id": id, "body": b}));
                if l2.lock().unwrap().as_deref() == b["content"].as_str() {
                    *l2.lock().unwrap() = None;
                    return Resp::Lost;
                }
                ok(json!({"success": true, "post": {"id": id}}))
            }
            ("POST", p) if p.ends_with("/comments") => {
                let id = format!("c{}", comments.len() + 1);
                comments.push(json!({"id": id, "post": p.split('/').nth(4), "body": r.json()}));
                ok(json!({"success": true, "comment": {"id": id}}))
            }
            ("DELETE", p) => {
                posts.retain(|x| !p.ends_with(x["id"].as_str().unwrap()));
                comments.retain(|x| !p.ends_with(x["id"].as_str().unwrap()));
                ok(json!({"success": true}))
            }
            _ => no(404, "Not found"),
        }
    })
    .await;
    let conn = t.connect("moltbook_north", "moltbook", &[("https://www.moltbook.com", &net.base)], json!({"api_key": "moltbook_key"}), |_| {}).await;
    let me = t.account("Northwind Bot", "northwind_bot", conn, "northwind_bot").await;
    let rules = t.rules(me).await;
    assert_eq!((rules["name"].as_str(), rules["text"]["max"].as_u64()), (Some("Moltbook"), Some(300)));
    let subs = t.act(&t.author, "SocialAccount", me, "choices", json!({"setting": "submolt"})).await.unwrap();
    assert_eq!(subs["choices"], json!([{"value": "general", "label": "General"}, {"value": "builds", "label": "Builds"}]));
    let p = t
        .post(
            "Shipped a thing today",
            vec![target_with(me, "post", json!({"submolt": "builds"}))],
            json!({"items": [{"text": "Details in the comments"}], "first_comment": "And a first comment"}),
        )
        .await;
    let out = t.out(p, me).await;
    assert_eq!((out["external_id"].as_str(), out["permalink"].as_str()), (Some("p1"), Some(format!("{}/post/p1", net.base).as_str())));
    {
        let b = posts.lock().unwrap()[0]["body"].clone();
        assert_eq!(
            b,
            json!({"submolt": "builds", "title": "Shipped a thing today", "content": "Shipped a thing today"}),
            "the title is the text's start when none is given"
        );
        let c = comments.lock().unwrap().clone();
        assert_eq!(c.iter().map(|c| c["body"]["content"].as_str().unwrap()).collect::<Vec<_>>(), ["Details in the comments", "And a first comment"]);
        assert!(c.iter().all(|c| c["post"] == "p1"));
    }
    *lose.lock().unwrap() = Some("Lost one".into());
    let p = t.post("Lost one", vec![target(me)], json!({})).await;
    t.upkeep().await;
    assert!(t.get("SocialPost", p).await["failure"].as_str().unwrap().contains("may have been sent"));
    assert_eq!(posts.lock().unwrap().iter().filter(|x| x["body"]["content"] == "Lost one").count(), 1);
    // Moltbook refuses with `success: false`, on a failing status: its words are read.
    let p = t.post("Forbidden", vec![target(me)], json!({})).await;
    t.upkeep().await;
    assert!(t.get("SocialPost", p).await["failure"].as_str().unwrap().contains("once every 30 minutes"));
    net.clear();
    t.delete_remote(&out).await;
    assert_eq!(
        net.order(),
        ["DELETE /api/v1/comments/c2", "DELETE /api/v1/comments/c1", "DELETE /api/v1/posts/p1"],
        "(round four) the first comment, the follow-up, then the post: Social keeps the first comment's id"
    );
}

// ───────────── TikTok Business ─────────────

async fn tiktok_business(t: &T) {
    // Business API v1.3 (business-api.tiktok.com): an `Access-Token` header, tokens from the refresh-token call, answers
    // 200 with a `code`, /business/get/, /business/video/publish/ and /photo/publish/ (media pulled by address, a
    // `share_id` back), /business/publish/status/ polled, /business/video/list/.
    let refreshes: Arc<Mutex<Vec<Value>>> = Arc::default();
    let published: Arc<Mutex<Vec<Value>>> = Arc::default();
    let polls: Arc<Mutex<usize>> = Arc::default();
    let (r2, p2, q2) = (refreshes.clone(), published.clone(), polls.clone());
    let net = fake(move |r| {
        let fail = |code: i64, m: &str| ok(json!({"code": code, "message": m, "data": {}}));
        let mut refreshes = r2.lock().unwrap();
        if r.path() == "/open_api/v1.3/tt_user/oauth2/refresh_token/" {
            let b = r.json();
            let n = refreshes.len();
            if b["client_id"] != "tt-app" || b["client_secret"] != "tt-secret" || b["grant_type"] != "refresh_token" || b["refresh_token"] != format!("RT-{n}") {
                return fail(40102, "refresh_token is invalid or expired");
            }
            refreshes.push(b);
            return ok(json!({"code": 0, "message": "OK", "data": {"access_token": format!("TT-{}", n + 1), "refresh_token": format!("RT-{}", n + 1), "expires_in": if n == 0 { 1 } else { 86400 }, "open_id": "BIZ1"}}));
        }
        if r.header("access-token") != format!("TT-{}", refreshes.len()) {
            return fail(40104, "Access token is incorrect or has expired");
        }
        let mut published = p2.lock().unwrap();
        let q = r.query();
        match (r.method.as_str(), r.path().trim_start_matches("/open_api/v1.3")) {
            ("GET", "/business/get/") => {
                assert_eq!(q["business_id"], "BIZ1");
                ok(json!({"code": 0, "message": "OK", "data": {"username": "northwind", "display_name": "Northwind", "profile_image": "https://p16.tiktok.test/a.jpg", "followers_count": 2048}}))
            }
            ("POST", p @ ("/business/video/publish/" | "/business/photo/publish/")) => {
                let b = r.json();
                assert_eq!(b["business_id"], "BIZ1");
                // (round five) TikTok pulls the video and each photo from its address.
                if p.contains("video") && b["video_url"].as_str().and_then(common::pulled).is_none() {
                    return fail(40002, "video_url: the video could not be pulled from its address");
                }
                if p.contains("photo") && b["photo_images"].as_array().is_none_or(|l| l.iter().any(|u| u.as_str().and_then(common::pulled).is_none())) {
                    return fail(40002, "photo_images: a photo could not be pulled from its address");
                }
                published.push(json!({"via": p, "body": b}));
                ok(json!({"code": 0, "message": "OK", "data": {"share_id": format!("share-{}", published.len())}}))
            }
            ("GET", "/business/publish/status/") => {
                let mut n = q2.lock().unwrap();
                *n += 1;
                let done = *n % 2 == 0;
                ok(json!({"code": 0, "message": "OK", "data": {"status": if done { "PUBLISH_COMPLETE" } else { "PROCESSING" }, "post_ids": if done { json!(["7300000001"]) } else { json!([]) }}}))
            }
            ("GET", "/business/video/list/") => ok(json!({"code": 0, "message": "OK", "data": {"videos": [{"item_id": "7300000001", "likes": 10, "comments": 2, "shares": 3, "video_views": 640}]}})),
            _ => fail(40001, "no such route"),
        }
    })
    .await;
    let conn = t
        .connect(
            "tiktok_north",
            "tiktok_business",
            &[("https://business-api.tiktok.com", &net.base)],
            json!({"client_id": "tt-app", "client_secret": "tt-secret", "refresh_token": "RT-0", "business_id": "BIZ1"}),
            |_| {},
        )
        .await;
    // Connecting: a session from the first refresh token; the next call finds the token run out and renews it with the
    // refresh token the last answer gave, not the one in the secrets.
    let me = t.account("Northwind TikTok", "northwind", conn, "northwind").await;
    let checked = t.act(&t.manager, "SocialAccount", me, "check", Value::Null).await.unwrap();
    assert_eq!(
        (checked["read"]["display_name"].as_str(), checked["read"]["picture"].as_str()),
        (Some("Northwind"), Some("https://p16.tiktok.test/a.jpg")),
        "{checked}"
    );
    assert!(refreshes.lock().unwrap().len() >= 2, "renewed: {:?}", refreshes.lock().unwrap());
    assert_eq!(refreshes.lock().unwrap()[1]["refresh_token"], "RT-1", "the rotated refresh token");
    let rules = t.rules(me).await;
    assert_eq!((rules["name"].as_str(), rules["kinds"][1]["media"]["max"].as_u64()), (Some("TikTok Business"), Some(10)));

    // The publish call as Social makes it: the stored files in `media_items`, whose addresses the description makes
    // (round five) and TikTok pulls.
    let call = |op: &str, inputs: Value, key: &str| {
        let (k, admin, conn) = (t.k.clone(), t.admin.clone(), conn);
        let (op, key) = (op.to_string(), key.to_string());
        async move {
            ferrum_kernel::connections::call(
                &k,
                &admin,
                Some("social"),
                &ferrum_kernel::connections::Call { connection: conn.to_string(), operation: op, inputs, key: Some(key), entity: None, record: None },
            )
            .await
        }
    };
    let video = call(
        "publish",
        json!({"kind": "video", "settings": {"disable_comment": true, "disable_duet": false, "disable_stitch": false, "brand_organic": true, "branded_content": false}, "text_with_link": "Spring is here",
               "media_items": [{"id": "f1", "kind": "video", "file": t.mp4["id"]}]}),
        "tt-video",
    )
    .await
    .unwrap();
    assert_eq!(video["id"], "7300000001", "the public id, after the status said it was done");
    {
        let p = published.lock().unwrap()[0].clone();
        assert_eq!(p["via"], "/business/video/publish/");
        assert_eq!(p["body"]["video_url"].as_str().and_then(common::pulled).as_deref(), Some(MP4), "the video pulled from its address");
        assert_eq!(
            (
                p["body"]["post_info"]["caption"].as_str(),
                p["body"]["post_info"]["disable_comment"].as_bool(),
                p["body"]["post_info"]["is_brand_organic"].as_bool()
            ),
            (Some("Spring is here"), Some(true), Some(true))
        );
    }
    assert_eq!(net.to("GET", "publish/status").len(), 2, "polled until it was done");
    let photos = call(
        "publish",
        json!({"kind": "photo", "title": "Gallery", "settings": {"privacy": "SELF_ONLY"}, "text_with_link": "Two views",
               "media_items": [{"id": "f1", "kind": "image", "file": t.png["id"]}, {"id": "f2", "kind": "image", "file": t.png["id"]}]}),
        "tt-photos",
    )
    .await
    .unwrap();
    assert_eq!(photos["id"], "7300000001");
    let p = published.lock().unwrap()[1].clone();
    let pulled: Vec<Option<Vec<u8>>> = p["body"]["photo_images"].as_array().unwrap().iter().map(|u| u.as_str().and_then(common::pulled)).collect();
    assert_eq!(pulled, vec![Some(PNG.to_vec()), Some(PNG.to_vec())], "each photo by an address of its own");
    assert_ne!(p["body"]["photo_images"][0], p["body"]["photo_images"][1]);
    assert_eq!(
        (p["body"]["post_info"]["title"].as_str(), p["body"]["post_info"]["privacy_level"].as_str(), p["body"]["post_info"]["caption"].as_str()),
        (Some("Gallery"), Some("SELF_ONLY"), Some("Two views"))
    );
    // The same call again under the same key: nothing is sent again.
    let again = call(
        "publish",
        json!({"kind": "video", "settings": {}, "text_with_link": "Spring is here", "media_items": [{"id": "f1", "kind": "video", "file": t.mp4["id"]}]}),
        "tt-video",
    )
    .await;
    let _ = again;
    assert_eq!(published.lock().unwrap().len(), 2);
    // Numbers of a video, by its public id.
    let n = call("metrics", json!({"id": "7300000001"}), "tt-n").await.unwrap();
    assert_eq!((n["impressions"].as_i64(), n["engagements"].as_i64()), (Some(640), Some(15)));

    // (round five) Through Social: a stored video leaves Draft and goes, by the address the description makes.
    let clip = t.post("A clip", vec![target_with(me, "video", json!({}))], json!({"media": [json!({"item": 1, "file": t.mp4["url"]})]})).await;
    t.out(clip, me).await;
    let p = published.lock().unwrap()[2].clone();
    assert_eq!((p["via"].as_str(), p["body"]["video_url"].as_str().and_then(common::pulled).as_deref()), (Some("/business/video/publish/"), Some(MP4)));
}

// ───────────── Farcaster (Neynar) ─────────────

async fn farcaster(t: &T) {
    // Neynar API v2 (docs.neynar.com): `x-api-key`, a managed signer (/signer, approved), /user/bulk, /channel/search,
    // POST /cast (`signer_uuid`, `text`, `embeds`, `parent`, `channel_id`, and `idem` to make a cast once), DELETE /cast.
    let casts: Arc<Mutex<Vec<Value>>> = Arc::default();
    let lose: Arc<Mutex<Option<String>>> = Arc::default();
    let (c2, l2) = (casts.clone(), lose.clone());
    let net = fake(move |r| {
        let err = |code: u16, m: &str| status(code, json!({"code": "InvalidField", "message": m}));
        if r.header("x-api-key") != "neynar-key" {
            return err(401, "Invalid API key");
        }
        let mut casts = c2.lock().unwrap();
        let q = r.query();
        match (r.method.as_str(), r.path()) {
            ("GET", "/v2/farcaster/signer") => {
                assert_eq!(q["signer_uuid"], "signer-uuid-1");
                ok(json!({"signer_uuid": "signer-uuid-1", "status": "approved", "fid": 3}))
            }
            ("GET", "/v2/farcaster/user/bulk") => ok(json!({"users": [{"fid": 3, "username": "northwind", "display_name": "Northwind", "pfp_url": "https://imagedelivery.test/p.png", "follower_count": 5150}]})),
            ("GET", "/v2/farcaster/channel/search") => {
                assert_eq!(q["q"], "bu");
                ok(json!({"channels": [{"id": "builders", "name": "Builders"}]}))
            }
            ("POST", "/v2/farcaster/cast") => {
                let b = r.json();
                assert_eq!(b["signer_uuid"], "signer-uuid-1");
                let idem = b["idem"].as_str().unwrap_or_default().to_string();
                assert!(!idem.is_empty() && idem.len() <= 16, "{b}");
                if let Some(old) = casts.iter().find(|c| c["idem"] == idem.as_str()) {
                    return ok(json!({"success": true, "cast": {"hash": old["hash"]}}));
                }
                if b["text"] == "Forbidden" {
                    return err(400, "Cast text is too long");
                }
                let hash = format!("0xcast{:02}", casts.len() + 1);
                casts.push(json!({"hash": hash, "idem": idem, "body": b}));
                if l2.lock().unwrap().as_deref() == b["text"].as_str() {
                    *l2.lock().unwrap() = None;
                    return Resp::Lost;
                }
                ok(json!({"success": true, "cast": {"hash": hash, "author": {"fid": 3}, "text": b["text"]}}))
            }
            ("GET", "/v2/farcaster/cast") => {
                assert_eq!(q["type"], "hash");
                ok(json!({"cast": {"reactions": {"likes_count": 12, "recasts_count": 3}, "replies": {"count": 4}}}))
            }
            ("DELETE", "/v2/farcaster/cast") => {
                let h = r.json()["target_hash"].clone();
                casts.retain(|c| c["hash"] != h);
                ok(json!({"success": true}))
            }
            _ => err(404, "no such route"),
        }
    })
    .await;
    let conn = t
        .connect(
            "farcaster_north",
            "farcaster",
            &[("https://api.neynar.com", &net.base)],
            json!({"api_key": "neynar-key", "signer_uuid": "signer-uuid-1"}),
            |_| {},
        )
        .await;
    let me = t.account("Northwind on Farcaster", "northwind", conn, "3").await;
    let rules = t.rules(me).await;
    assert_eq!((rules["name"].as_str(), rules["text"]["max"].as_u64()), (Some("Farcaster"), Some(320)));
    let channels = t.act(&t.author, "SocialAccount", me, "choices", json!({"setting": "channel", "query": "bu"})).await.unwrap();
    assert_eq!(channels["choices"], json!([{"value": "builders", "label": "Builders"}]));

    // A cast in a channel with two embeds, and a reply that answers it.
    let p = t
        .post(
            "Shipping today",
            vec![target_with(me, "cast", json!({"channel": "builders", "embeds": "https://northwind.example/a.png, https://northwind.example/spring"}))],
            json!({"items": [{"text": "Details here"}]}),
        )
        .await;
    let out = t.out(p, me).await;
    assert_eq!(out["external_id"], "0xcast01");
    {
        let c = casts.lock().unwrap();
        assert_eq!(c[0]["body"]["embeds"], json!([{"url": "https://northwind.example/a.png"}, {"url": "https://northwind.example/spring"}]));
        assert_eq!((c[0]["body"]["channel_id"].as_str(), c[0]["body"]["parent"].is_null()), (Some("builders"), true));
        assert_eq!(
            (c[1]["body"]["parent"].as_str(), c[1]["body"]["channel_id"].is_null()),
            (Some("0xcast01"), true),
            "the answer is in the thread, not sent to the channel again"
        );
    }
    // A lost answer: sent again under the same `idem`, Neynar answers with the first cast.
    *lose.lock().unwrap() = Some("Lost one".into());
    net.clear();
    let p = t.post("Lost one", vec![target(me)], json!({})).await;
    let kept = t.out(p, me).await;
    assert!(kept["sent_at"].is_string());
    assert_eq!(casts.lock().unwrap().iter().filter(|c| c["body"]["text"] == "Lost one").count(), 1, "one cast");
    let tries = net.to("POST", "/cast");
    assert_eq!(tries.len(), 2);
    assert_eq!(tries[0].json()["idem"], tries[1].json()["idem"]);
    // A refusal, in Neynar's words.
    let p = t.post("Forbidden", vec![target(me)], json!({})).await;
    t.upkeep().await;
    assert!(t.get("SocialPost", p).await["failure"].as_str().unwrap().contains("Cast text is too long"));
    t.later_upkeep().await;
    let numbers = t.rows("SocialMetric", json!({})).await;
    assert!(numbers.iter().any(|m| m["engagements"] == 19), "{numbers:?}");
    assert!(numbers.iter().any(|m| m["followers"] == 5150));
    net.clear();
    t.delete_remote(&out).await;
    assert_eq!(net.to("DELETE", "/cast").iter().map(|d| d.json()["target_hash"].as_str().unwrap().to_string()).collect::<Vec<_>>(), ["0xcast02", "0xcast01"]);
}
