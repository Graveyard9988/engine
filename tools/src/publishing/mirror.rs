use super::*;
use anyhow::Result;
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use reqwest::blocking::{
    Client,
    multipart::{Form, Part},
};
const CHANNEL: &str = "@entinyGramStorage";
fn form() -> Form {
    Form::new()
        .text("chat_id", CHANNEL)
        .text("disable_notification", "true")
}
fn send(token: &str, method: &str, body: Form, timeout: u64) -> Result<Value> {
    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(timeout))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let response = client
        .post(format!("https://api.telegram.org/bot{token}/{method}"))
        .multipart(body)
        .send()
        .map_err(|e| e.without_url())?;
    ensure!(
        response.status().is_success(),
        "Telegram {method} failed ({})",
        response.status()
    );
    let reply: Value = response.json().map_err(|e| e.without_url())?;
    ensure!(reply["ok"] == true, "Telegram rejected {method}");
    Ok(reply["result"].clone())
}
fn document(name: &str, b: Vec<u8>) -> Result<Part> {
    Ok(Part::bytes(b)
        .file_name(name.to_owned())
        .mime_str("application/octet-stream")?)
}
fn post_id(post: &Value) -> Result<u64> {
    post["message_id"]
        .as_u64()
        .filter(|id| (1..=catalog::SAFE).contains(id))
        .context("missing Telegram message id")
}
pub fn scanner(abi: &str, digest: &str) -> Result<()> {
    let token = env::var("ENGINE_MIRROR_BOT_TOKEN")?;
    ensure!(
        !token.is_empty() && [ARM, V7, "x86_64"].contains(&abi) && hex(digest, 64),
        "invalid scanner parameters"
    );
    let b = read(
        root().join(format!("scanner/modules/{abi}/{digest}.so")),
        8 << 20,
    )?;
    let len = b.len();
    ensure!(len > 0 && sha(&b) == digest, "scanner digest mismatch");
    let name = format!("scanner_{}.bin", &digest[..32]);
    let caption = format!(
        "#scanner{}\nentinyGram plugin scanner · {abi}\nSHA-256 {digest}",
        &digest[..32]
    );
    let post = send(
        &token,
        "sendDocument",
        form()
            .part("document", document(&name, b)?)
            .text("caption", caption.clone()),
        90,
    )?;
    ensure!(
        post["document"]["file_name"] == name
            && post["document"]["file_size"] == len
            && post["caption"] == caption,
        "verify Telegram post before retrying"
    );
    println!("https://t.me/entinyGramStorage/{}", post_id(&post)?);
    Ok(())
}
pub fn scanner_index(path: &Path) -> Result<()> {
    let token = env::var("ENGINE_MIRROR_BOT_TOKEN")?;
    let index = String::from_utf8(read(path, 4000)?)?;
    ensure!(
        !token.is_empty() && index.lines().count() == 2,
        "invalid scanner index"
    );
    let text = format!("#scannerindex\n{}", index.trim());
    let post = send(&token, "sendMessage", form().text("text", text), 90)?;
    println!("https://t.me/entinyGramStorage/{}", post_id(&post)?);
    Ok(())
}
pub fn indexes(
    c: &catalog::Catalog,
    files: &[Vec<u8>; 2],
    dir: &Path,
    mut upload: impl FnMut(Form) -> Result<Value>,
) -> Result<Vec<String>> {
    ensure!(matches!(c.engines.len(), 2 | 4), "unexpected pairs");
    let mut lines = vec![
        format!("#eg{}", c.engines[0].host_build),
        B64.encode(&files[0]),
        std::str::from_utf8(&files[1])?.trim().to_owned(),
    ];
    ensure!(lines.join("\n").len() + 48 <= 4096, "index too large");
    let mut albums = Vec::new();
    for abi in [ARM, V7].into_iter().take(c.engines.len() / 2) {
        let mut body = form();
        let mut pair = Vec::new();
        let mut media = Vec::new();
        let mut host = None;
        for id in IDS {
            let e = c
                .engines
                .iter()
                .find(|e| e.abi == abi && e.id == id)
                .context("missing document")?;
            ensure!(
                hex(&e.host_build, 40)
                    && host.is_none_or(|h| h == e.host_build)
                    && e.size <= 50_000_000,
                "unexpected album"
            );
            host = Some(e.host_build.as_str());
            let b = read(dir.join(&e.asset), e.size)?;
            ensure!(
                b.len() as u64 == e.size && sha(&b) == e.sha256,
                "document mismatch"
            );
            body = body.part(id, document(&e.asset, b)?);
            media.push(json!({"type":"document","media":format!("attach://{id}")}));
            pair.push(e);
        }
        albums.push((pair, body.text("media", serde_json::to_string(&media)?)));
    }
    let mut ids = BTreeSet::new();
    for (pair, body) in albums {
        let response = upload(body)?;
        for e in pair {
            let post = response
                .as_array()
                .context("invalid Telegram album")?
                .iter()
                .find(|m| {
                    m["document"]["file_name"] == e.asset && m["document"]["file_size"] == e.size
                })
                .context("missing Telegram document")?;
            let id = post_id(post)?;
            ensure!(ids.insert(id), "duplicate message id");
            lines.push(id.to_string());
        }
    }
    let mut out = Vec::new();
    if lines.len() == 7 {
        out.push(lines[..5].join("\n"))
    }
    out.push(lines.join("\n"));
    Ok(out)
}
pub fn publish() -> Result<()> {
    let token = env::var("ENGINE_MIRROR_BOT_TOKEN").unwrap_or_default();
    if token.is_empty() {
        println!("::warning::Telegram mirror disabled until ENGINE_MIRROR_BOT_TOKEN is configured");
        return Ok(());
    }
    let files = catalog::load(Path::new("signed"))?;
    let c = catalog::verify(&files, &catalog::pin()?, catalog::now(), 1, false)?;
    for text in indexes(&c, &files, Path::new("packs"), |body| {
        send(&token, "sendMediaGroup", body, 120)
    })? {
        let post = send(&token, "sendMessage", form().text("text", text), 120)?;
        println!(
            "Published https://t.me/entinyGramStorage/{}",
            post_id(&post)?
        );
    }
    Ok(())
}
