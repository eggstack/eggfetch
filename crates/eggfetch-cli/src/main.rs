//! Command-line interface for eggfetch.
//!
//! A full HTTP client CLI powered by [`eggfetch_core`]. Supports all
//! HTTP methods, headers, query parameters, request bodies, multipart
//! uploads, authentication, proxies, retries, and streaming.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use bytes::Bytes;
use clap::Parser;
use eggfetch_core::cookie::CookieJar;
use eggfetch_core::{
    AuthScheme, Client, Headers, HttpVersionPolicy, Method, Multipart, NoProxy, Proxy,
    RedirectPolicy, RequestBody, RequestBuilder, Response, RetryPolicy, Timeout, TlsConfig,
};
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::io::IsTerminal;
use tokio::io::AsyncWriteExt;

fn select_http_version_policy(cli: &Cli) -> Result<HttpVersionPolicy> {
    let policy = if cli.http2 {
        require_capability(ProtocolCapability::Http2)?;
        HttpVersionPolicy::Http2Only
    } else if cli.http3 {
        require_capability(ProtocolCapability::Http3)?;
        HttpVersionPolicy::Http3Only
    } else if cli.http1 {
        HttpVersionPolicy::Http1Only
    } else {
        HttpVersionPolicy::Auto { allow_http3: false }
    };
    Ok(policy)
}

fn parse_method(cli: &Cli) -> Result<Method> {
    let method_str = detect_method(cli);
    Method::from_bytes(method_str.as_bytes())
        .with_context(|| format!("invalid HTTP method: {method_str}"))
}

fn write_completions(shell: &Shell) {
    let mut cmd = <Cli as clap::CommandFactory>::command();
    let bin_name = "eggfetch";
    let writer = std::io::stdout();
    match shell {
        Shell::Bash => clap_complete::generate(
            clap_complete::shells::Bash,
            &mut cmd,
            bin_name,
            &mut writer.lock(),
        ),
        Shell::Zsh => clap_complete::generate(
            clap_complete::shells::Zsh,
            &mut cmd,
            bin_name,
            &mut writer.lock(),
        ),
        Shell::Fish => clap_complete::generate(
            clap_complete::shells::Fish,
            &mut cmd,
            bin_name,
            &mut writer.lock(),
        ),
        Shell::PowerShell => clap_complete::generate(
            clap_complete::shells::PowerShell,
            &mut cmd,
            bin_name,
            &mut writer.lock(),
        ),
        Shell::Elvish => clap_complete::generate(
            clap_complete::shells::Elvish,
            &mut cmd,
            bin_name,
            &mut writer.lock(),
        ),
    }
}

async fn build_cookie_jar(cli: &Cli) -> Result<Option<CookieJar>> {
    if cli.cookie_jar.is_none() && cli.cookie.is_empty() {
        return Ok(None);
    }
    let jar = match cli.cookie_jar {
        Some(ref path) => load_cookie_jar(path).await?,
        None => CookieJar::new(),
    };
    for c in &cli.cookie {
        let (name, value) = parse_query(c)?;
        jar.set_default_cookie(name.to_owned(), value.to_owned())
            .map_err(|e| anyhow::anyhow!("invalid --cookie '{c}': {e}"))?;
    }
    Ok(Some(jar))
}

async fn load_cookie_jar(path: &std::path::Path) -> Result<CookieJar> {
    let content = tokio::fs::read_to_string(path)
        .await
        .with_context(|| format!("failed to read cookie jar: {}", path.display()))?;
    let jar = CookieJar::new();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((name, value)) = line.split_once('=') {
            if let Err(e) = jar.set_default_cookie(name.trim().to_owned(), value.trim().to_owned())
            {
                // Never echo the raw line: it carries the cookie value.
                let name: String = name.trim().chars().take(64).collect();
                eprintln!("Warning: skipping invalid cookie jar line for cookie '{name}': {e}");
            }
        } else if !line.is_empty() {
            eprintln!(
                "Warning: skipping unrecognized cookie jar line ({} bytes)",
                line.len()
            );
        }
    }
    Ok(jar)
}

fn build_proxy(proxy_url: &str, cli: &Cli) -> Result<Proxy> {
    let mut proxy = Proxy::all(proxy_url)?;
    if let Some(ref proxy_auth_str) = cli.proxy_auth {
        let (user, pass) = proxy_auth_str
            .split_once(':')
            .context("proxy-auth must be in USER:PASS format")?;
        proxy = proxy.auth(eggfetch_core::ProxyAuth::basic(user, pass)?);
    }
    if let Some(ref no_proxy_str) = cli.no_proxy {
        proxy = proxy.no_proxy(NoProxy::parse(no_proxy_str)?);
    }
    Ok(proxy)
}

fn build_tls_config(cli: &Cli) -> Result<TlsConfig> {
    let mut tls_builder = TlsConfig::builder();
    if cli.no_verify {
        tls_builder = tls_builder.danger_accept_invalid_certs(true);
    }
    if let Some(ref ca_path) = cli.cacert {
        tls_builder = tls_builder.ca_certificate_path(ca_path)?;
    }
    if let (Some(ref cert_path), Some(ref key_path)) = (&cli.cert, &cli.key) {
        tls_builder = tls_builder.client_cert_path(cert_path, key_path)?;
    }
    if let Some(policy) = cli.pqc.as_deref() {
        if cli.no_verify {
            anyhow::bail!("--pqc requires TLS certificate and hostname verification");
        }
        #[cfg(feature = "tls-aws-lc-pqc")]
        {
            use eggfetch_core::PqcPolicy;
            let policy = match policy {
                "prefer-hybrid" => PqcPolicy::PreferHybrid,
                "require-hybrid" => PqcPolicy::RequireHybrid,
                _ => anyhow::bail!("unknown PQC policy: {policy}"),
            };
            tls_builder = tls_builder.pqc_policy(policy);
        }
        #[cfg(not(feature = "tls-aws-lc-pqc"))]
        anyhow::bail!("PQC policy {policy} requires a build with tls-aws-lc-pqc");
    }
    Ok(tls_builder.build())
}

fn build_retry_policy(cli: &Cli) -> Option<RetryPolicy> {
    let attempts = cli.retry?;
    let mut retry_builder = RetryPolicy::builder().max_attempts(attempts);
    if let Some(delay) = cli.retry_delay {
        // Plain inter-retry delay: pin the backoff factor to 1.
        retry_builder = retry_builder
            .initial_delay(Duration::from_secs(delay))
            .backoff_factor(1.0);
    }
    Some(retry_builder.build())
}

async fn build_client(cli: &Cli) -> Result<Client> {
    let follow = cli.follow && !cli.no_follow;
    let mut redirect_policy = RedirectPolicy::new(follow, cli.max_redirects);
    if cli.no_downgrade {
        redirect_policy =
            redirect_policy.with_downgrade(eggfetch_core::RedirectDowngradePolicy::Deny);
    }
    let mut client_builder = Client::builder().redirect_policy(redirect_policy);

    if let Some(ref auth_str) = cli.auth {
        let (user, pass) = auth_str
            .split_once(':')
            .context("auth must be in USER:PASS format")?;
        client_builder = client_builder.auth(AuthScheme::basic(user, pass)?);
    }
    if let Some(ref token) = cli.bearer {
        client_builder = client_builder.auth(AuthScheme::bearer(token)?);
    }
    if let Some(jar) = build_cookie_jar(cli).await? {
        client_builder = client_builder.cookie_jar(jar);
    }

    // --proxy-auth/--no-proxy without --proxy would be silently ignored.
    if cli.proxy.is_none() && (cli.proxy_auth.is_some() || cli.no_proxy.is_some()) {
        anyhow::bail!("--proxy-auth and --no-proxy require --proxy");
    }
    if let Some(ref proxy_url) = cli.proxy {
        client_builder = client_builder.proxy(build_proxy(proxy_url, cli)?);
    }

    client_builder = client_builder.tls_config(build_tls_config(cli)?);

    let protocol_count = [cli.http1, cli.http2, cli.http3]
        .into_iter()
        .filter(|enabled| *enabled)
        .count();
    if protocol_count > 1 {
        anyhow::bail!("--http1, --http2, and --http3 are mutually exclusive");
    }
    // mTLS requires both halves; one-sided configuration would silently skip client auth.
    if cli.cert.is_some() != cli.key.is_some() {
        anyhow::bail!("--cert and --key must be provided together for mTLS");
    }
    client_builder = client_builder.http_version_policy(select_http_version_policy(cli)?);

    if let Some(max_size) = cli.max_body_size {
        client_builder = client_builder.max_decoded_body_size(max_size);
    }
    if let Some(ratio) = cli.max_decompression_ratio {
        client_builder = client_builder.max_decompression_ratio(ratio);
    }
    if let Some(retry) = build_retry_policy(cli) {
        client_builder = client_builder.retry(retry);
    }
    Ok(client_builder.build())
}

async fn build_multipart_body(cli: &Cli) -> Result<(RequestBody, String)> {
    let mut multipart = Multipart::new();
    for f in &cli.form {
        let (name, value) = parse_form(f)?;
        multipart = multipart.text(&name, &value)?;
    }
    for f in &cli.file {
        let (name, path, filename) = parse_file_part(f)?;
        let data = tokio::fs::read(&path)
            .await
            .with_context(|| format!("failed to read file: {path}"))?;
        let fname = filename.unwrap_or_else(|| {
            std::path::Path::new(&path)
                .file_name()
                .map_or_else(|| name.clone(), |n| n.to_string_lossy().into_owned())
        });
        let mime = guess_mime(&path);
        multipart = multipart.bytes(&name, &fname, mime, Bytes::from(data))?;
    }
    let boundary = multipart.boundary().as_str().to_owned();
    Ok((multipart.into_body(), boundary))
}

async fn apply_body(
    req_builder: RequestBuilder,
    cli: &mut Cli,
    has_content_type: bool,
) -> Result<RequestBuilder> {
    let has_form = !cli.form.is_empty();
    let has_files = !cli.file.is_empty();
    let has_body = cli.body.is_some();
    let has_body_file = cli.body_file.is_some();
    let has_json = cli.json.is_some();

    let body_count = [has_form, has_files, has_body, has_body_file, has_json]
        .iter()
        .filter(|&&x| x)
        .count();

    if body_count > 1 && !(has_form && has_files && body_count == 2) {
        anyhow::bail!(
            "--body/--body-file/--json are mutually exclusive with --form/--file; --form and --file may be combined for multipart"
        );
    }

    if has_json {
        let Some(json_str) = cli.json.as_deref() else {
            anyhow::bail!("--json body is missing");
        };
        let _value: Value = serde_json::from_str(json_str).context("invalid JSON body string")?;
        let req_builder = if has_content_type {
            req_builder
        } else {
            req_builder.header("content-type", "application/json")
        };
        Ok(req_builder.body(json_str))
    } else if has_body {
        let Some(body) = cli.body.take() else {
            anyhow::bail!("--body is missing");
        };
        Ok(req_builder.body(body))
    } else if has_body_file {
        let Some(body_file) = cli.body_file.as_deref() else {
            anyhow::bail!("--body-file is missing");
        };
        let body_bytes = read_body_file(body_file).await?;
        Ok(req_builder.body(body_bytes))
    } else if has_files {
        let (body, boundary) = build_multipart_body(cli).await?;
        let req_builder = if has_content_type {
            req_builder
        } else {
            let content_type = format!("multipart/form-data; boundary={boundary}");
            req_builder.header("content-type", &content_type)
        };
        Ok(req_builder.body(body))
    } else if has_form {
        let mut params = Vec::new();
        for f in &cli.form {
            let (key, value) = parse_form(f)?;
            params.push(format!(
                "{}={}",
                percent_encode(&key),
                percent_encode(&value)
            ));
        }
        let form_body = params.join("&");
        let req_builder = if has_content_type {
            req_builder
        } else {
            req_builder.header("content-type", "application/x-www-form-urlencoded")
        };
        Ok(req_builder.body(form_body))
    } else {
        Ok(req_builder)
    }
}

async fn build_request(client: &Client, cli: &mut Cli, method: Method) -> Result<RequestBuilder> {
    let mut req_builder = client.request(method, &cli.url)?;

    let mut headers = Headers::new();
    let mut has_content_type = false;
    for h in &cli.header {
        let (name, value) = parse_header(h)?;
        if name.eq_ignore_ascii_case("content-type") {
            has_content_type = true;
        }
        headers.append(name, value)?;
    }
    if !headers.is_empty() {
        req_builder = req_builder.headers(headers);
    }

    for q in &cli.query {
        let (key, value) = parse_query(q)?;
        req_builder = req_builder.query(key, value);
    }

    let mut request_timeout = cli.timeout.map(Timeout::from_secs).unwrap_or_default();
    if let Some(t) = cli.connect_timeout {
        request_timeout.connect = Some(Duration::from_secs(t));
    }
    if let Some(t) = cli.total_timeout {
        request_timeout.total = Some(Duration::from_secs(t));
    }
    if let Some(t) = cli.read_timeout {
        request_timeout.read = Some(Duration::from_secs(t));
    }
    if cli.timeout.is_some()
        || cli.connect_timeout.is_some()
        || cli.total_timeout.is_some()
        || cli.read_timeout.is_some()
    {
        req_builder = req_builder.timeout(request_timeout);
    }

    req_builder = apply_body(req_builder, cli, has_content_type).await?;

    if cli.no_compress {
        req_builder = req_builder.decompress(false);
    }
    Ok(req_builder)
}

async fn execute_request(req_builder: RequestBuilder) -> Result<Response> {
    #[allow(
        clippy::large_futures,
        reason = "the core RequestBuilder::send future is large because it carries the hyper and h2 state machine inline"
    )]
    let send_result = req_builder.send().await;
    send_result.map_err(Into::into)
}

fn check_status(cli: &Cli, status: http::StatusCode, is_success: bool) -> Result<()> {
    if cli.check_status && !is_success {
        return Err(StatusError(status.as_u16()).into());
    }
    Ok(())
}

fn print_response_headers(cli: &Cli, response: &Response, elapsed: Duration) {
    let status = response.status();
    if !response.history().is_empty() {
        eprintln!(
            "\n--- Redirect History ({} hops) ---",
            response.history().len()
        );
        for (i, entry) in response.history().iter().enumerate() {
            eprintln!(
                "  Hop {}: {} {} {}",
                i + 1,
                entry.status(),
                entry.url().path(),
                version_string(entry.version()),
            );
            eprint!("{}", format_headers(entry.headers(), cli.verbose, true));
        }
        eprintln!();
    }

    eprint!(
        "< HTTP/{} {} {}\r\n",
        version_string(response.version()),
        status.as_u16(),
        status.canonical_reason().unwrap_or("")
    );
    eprint!("{}", format_headers(response.headers(), cli.verbose, true));
    eprintln!("\n--- Response time: {:.3}s ---\n", elapsed.as_secs_f64());
}

async fn write_headers_only(cli: &Cli, response: &Response) -> Result<()> {
    let status = response.status();
    let header_str = format!(
        "HTTP/{} {} {}\r\n{}",
        version_string(response.version()),
        status.as_u16(),
        status.canonical_reason().unwrap_or(""),
        format_headers(response.headers(), false, true)
    );
    if let Some(ref path) = cli.output {
        let mut f = create_output_file(path, cli.no_clobber).await?;
        tokio::io::AsyncWriteExt::write_all(&mut f, header_str.as_bytes()).await?;
    } else {
        print!("{header_str}");
    }
    Ok(())
}

async fn write_json_response(
    cli: &Cli,
    response: &mut Response,
    elapsed: Duration,
    status: http::StatusCode,
    is_success: bool,
) -> Result<()> {
    let body_result = response.bytes().await;
    let body_len = body_result.as_ref().ok().map(bytes::Bytes::len);
    let mut json_errors: Vec<String> = Vec::new();
    if let Err(ref e) = body_result {
        json_errors.push(crate::output::redact_credentials(&e.to_string()));
    }

    let body_b64 = if cli.base64 {
        body_result.as_ref().ok().map(|b| base64_encode(b))
    } else {
        None
    };

    let mut json_val = build_json_response(
        response,
        elapsed,
        body_len,
        cli.base64,
        body_b64.as_deref(),
        &json_errors,
    );

    if !cli.json_output {
        // NDJSON emits redirect hops separately; drop the duplicate history.
        if let Some(obj) = json_val.as_object_mut() {
            obj.remove("history");
        }
    }

    if cli.json_output {
        let output = serde_json::to_string_pretty(&json_val)?;
        if let Some(ref path) = cli.output {
            let mut f = create_output_file(path, cli.no_clobber).await?;
            tokio::io::AsyncWriteExt::write_all(&mut f, output.as_bytes()).await?;
        } else {
            println!("{output}");
        }
    } else {
        let mut lines: Vec<Value> = Vec::new();
        for entry in response.history() {
            lines.push(json!({
                "type": "redirect",
                "status": entry.status().as_u16(),
                "url": safe_url_for_display(entry.url().as_str()),
                "version": version_string(entry.version()),
            }));
        }
        lines.push(json_val);
        if let Some(ref path) = cli.output {
            let output: String = lines
                .iter()
                .map(|l| serde_json::to_string(l).unwrap_or_default())
                .collect::<Vec<_>>()
                .join("\n");
            let mut f = create_output_file(path, cli.no_clobber).await?;
            tokio::io::AsyncWriteExt::write_all(&mut f, format!("{output}\n").as_bytes()).await?;
        } else {
            for line in &lines {
                println!("{}", serde_json::to_string(line)?);
            }
        }
    }
    // The record was emitted with the message in errors; still exit non-zero.
    if let Err(e) = body_result {
        return Err(e.into());
    }
    check_status(cli, status, is_success)
}

async fn create_unique_download_file(path: &std::path::Path) -> Result<(PathBuf, tokio::fs::File)> {
    let stem = path.file_stem().unwrap_or_default();
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    // O_CREAT|O_EXCL keeps concurrent downloads from truncating each other.
    let mut created: Option<(PathBuf, tokio::fs::File)> = None;
    for counter in 1u64.. {
        let candidate = format!("{} ({}){}", stem.to_string_lossy(), counter, ext);
        match tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
            .await
        {
            Ok(f) => {
                created = Some((PathBuf::from(candidate), f));
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => {
                anyhow::bail!("failed to create: {candidate} ({e})");
            }
        }
    }
    match created {
        Some(created) => Ok(created),
        None => {
            anyhow::bail!("could not find an unused filename for download after u64::MAX attempts")
        }
    }
}

async fn open_response_output(
    cli: &Cli,
    response: &Response,
) -> Result<(Option<PathBuf>, Option<tokio::fs::File>)> {
    if let Some(ref path) = cli.output {
        let f = create_output_file(path, cli.no_clobber).await?;
        return Ok((Some(path.clone()), Some(f)));
    }
    if cli.download {
        let filename = derive_filename(response).unwrap_or_else(|| "download".to_owned());
        let path = std::path::Path::new(&filename);
        if cli.no_clobber && path.exists() {
            anyhow::bail!(
                "output file already exists: {} (remove --no-clobber to allow overwrite)",
                path.display()
            );
        }
        if path.exists() {
            let (new_path, f) = create_unique_download_file(path).await?;
            return Ok((Some(new_path), Some(f)));
        }
        let f = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .await
            .with_context(|| format!("failed to create: {}", path.display()))?;
        return Ok((Some(path.to_path_buf()), Some(f)));
    }
    Ok((None, None))
}

fn warn_if_binary_to_terminal(response: &Response) {
    if std::io::stdout().is_terminal() {
        if let Some(ct) = response.headers().get("content-type") {
            if let Ok(ct_str) = ct.to_str() {
                if is_binary_content_type(ct_str) {
                    eprintln!("Warning: binary content type detected; writing to terminal may produce garbled output");
                }
            }
        }
    }
}

async fn write_streamed_response(
    cli: &Cli,
    response: &mut Response,
    elapsed: Duration,
) -> Result<()> {
    let (output_path, mut output_file) = open_response_output(cli, response).await?;
    if let Some(ref path) = output_path {
        eprintln!("Saving to: {}", path.display());
    }

    let mut stream = response.bytes_stream()?;
    warn_if_binary_to_terminal(response);
    let mut total_bytes: usize = 0;

    while let Some(chunk_result) = stream.next().await {
        let chunk = chunk_result?;
        total_bytes += chunk.len();

        if let Some(ref mut f) = output_file {
            f.write_all(&chunk).await?;
        } else {
            let mut stdout = tokio::io::stdout();
            stdout.write_all(&chunk).await?;
            stdout.flush().await?;
        }
    }

    if let Some(mut f) = output_file {
        f.flush().await?;
    }

    if cli.verbose {
        let status = response.status();
        eprintln!();
        eprintln!("Status: {}", status.as_u16());
        eprintln!("Body: {total_bytes} bytes");
        eprintln!("Time: {:.3}s", elapsed.as_secs_f64());
    }
    Ok(())
}

async fn write_response(cli: &Cli, mut response: Response, elapsed: Duration) -> Result<()> {
    let status = response.status();
    let is_success = status.is_success();

    if cli.json_output || cli.ndjson {
        return write_json_response(cli, &mut response, elapsed, status, is_success).await;
    }

    if cli.include || cli.verbose {
        print_response_headers(cli, &response, elapsed);
    }

    if cli.headers_only {
        write_headers_only(cli, &response).await?;
        return check_status(cli, status, is_success);
    }

    if cli.no_body {
        return check_status(cli, status, is_success);
    }

    write_streamed_response(cli, &mut response, elapsed).await?;
    check_status(cli, status, is_success)
}

async fn run(mut cli: Cli) -> Result<()> {
    if let Some(ref shell) = cli.generate_completion {
        write_completions(shell);
        return Ok(());
    }

    let method = parse_method(&cli)?;
    let client = build_client(&cli).await?;
    let request = build_request(&client, &mut cli, method).await?;

    let start = Instant::now();
    let response = execute_request(request).await?;
    write_response(&cli, response, start.elapsed()).await
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();

    // The subscriber has to be in place before the first engine event can
    // fire, so it is installed before the request is dispatched.
    #[cfg(feature = "tracing")]
    diagnostics::install();

    let result = tokio::select! {
        result = run(cli) => result,
        _ = tokio::signal::ctrl_c() => {
            eprintln!("\nInterrupted");
            return ExitCode::from(130u8);
        }
    };

    match result {
        Ok(()) => ExitCode::from(EXIT_SUCCESS),
        Err(err) => {
            if err.chain().any(|cause| {
                cause
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|io| io.kind() == std::io::ErrorKind::Interrupted)
            }) {
                return ExitCode::from(130);
            }
            if let Some(eggfetch_err) = err.downcast_ref::<eggfetch_core::Error>() {
                let code = map_error_to_exit_code(eggfetch_err);
                eprintln!(
                    "Error: {}",
                    crate::output::redact_credentials(&eggfetch_err.to_string())
                );
                ExitCode::from(code)
            } else if err.downcast_ref::<std::io::Error>().is_some() {
                eprintln!("I/O error: {err}");
                ExitCode::from(EXIT_IO)
            } else {
                eprintln!(
                    "Error: {}",
                    crate::output::redact_credentials(&err.to_string())
                );
                ExitCode::from(map_unknown_error_to_exit_code(&err))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_protocol_flag_does_not_enable_http3_discovery() {
        let cli = Cli::parse_from(["eggfetch", "https://localhost/"]);
        assert!(matches!(
            select_http_version_policy(&cli).unwrap(),
            HttpVersionPolicy::Auto { allow_http3: false }
        ));
    }

    #[cfg(feature = "http3")]
    #[test]
    fn explicit_http3_flag_selects_strict_http3() {
        let cli = Cli::parse_from(["eggfetch", "--http3", "https://localhost/"]);
        assert!(matches!(
            select_http_version_policy(&cli).unwrap(),
            HttpVersionPolicy::Http3Only
        ));
    }

    #[test]
    fn parse_header_valid() {
        let (name, value) = parse_header("Content-Type: application/json").unwrap();
        assert_eq!(name, "Content-Type");
        assert_eq!(value, "application/json");
    }

    #[test]
    fn parse_header_empty_value() {
        let (name, value) = parse_header("X-Custom:").unwrap();
        assert_eq!(name, "X-Custom");
        assert_eq!(value, "");
    }

    #[test]
    fn parse_header_no_colon() {
        assert!(parse_header("BadHeader").is_err());
    }

    #[test]
    fn parse_query_valid() {
        let (key, value) = parse_query("q=hello world").unwrap();
        assert_eq!(key, "q");
        assert_eq!(value, "hello world");
    }

    #[test]
    fn parse_query_no_equals() {
        assert!(parse_query("badquery").is_err());
    }

    #[test]
    fn parse_form_valid() {
        let (key, value) = parse_form("field=value").unwrap();
        assert_eq!(key, "field");
        assert_eq!(value, "value");
    }

    #[test]
    fn parse_file_part_basic() {
        let (name, path, filename) = parse_file_part("file=@/tmp/test.txt").unwrap();
        assert_eq!(name, "file");
        assert_eq!(path, "/tmp/test.txt");
        assert!(filename.is_none());
    }

    #[test]
    fn parse_file_part_with_filename() {
        let (name, path, filename) = parse_file_part("file=@/tmp/test.txt:custom.txt").unwrap();
        assert_eq!(name, "file");
        assert_eq!(path, "/tmp/test.txt");
        assert_eq!(filename.as_deref(), Some("custom.txt"));
    }

    #[test]
    fn parse_file_part_no_at() {
        assert!(parse_file_part("file=/tmp/test.txt").is_err());
    }

    #[test]
    fn parse_file_part_windows_path() {
        let (name, path, filename) = parse_file_part("file=@C:\\Users\\runner\\file.txt").unwrap();
        assert_eq!(name, "file");
        assert_eq!(path, "C:\\Users\\runner\\file.txt");
        assert!(filename.is_none());
    }

    #[test]
    fn parse_file_part_windows_path_with_filename() {
        let (name, path, filename) =
            parse_file_part("file=@C:\\Users\\runner\\file.txt:custom.txt").unwrap();
        assert_eq!(name, "file");
        assert_eq!(path, "C:\\Users\\runner\\file.txt");
        assert_eq!(filename.as_deref(), Some("custom.txt"));
    }

    #[test]
    fn detect_method_default_get() {
        let cli = Cli {
            method: None,
            url: "http://example.com".to_owned(),
            header: vec![],
            query: vec![],
            form: vec![],
            file: vec![],
            body: None,
            body_file: None,
            json: None,
            output: None,
            download: false,
            no_clobber: false,
            include: false,
            headers_only: false,
            no_body: false,
            json_output: false,
            ndjson: false,
            base64: false,
            timeout: None,
            connect_timeout: None,
            total_timeout: None,
            read_timeout: None,
            follow: true,
            no_follow: false,
            max_redirects: 20,
            no_downgrade: false,
            auth: None,
            bearer: None,
            cookie: vec![],
            cookie_jar: None,
            proxy: None,
            proxy_auth: None,
            no_proxy: None,
            no_verify: false,
            pqc: None,
            cacert: None,
            cert: None,
            key: None,
            retry: None,
            retry_delay: None,
            http1: false,
            http2: false,
            http3: false,
            no_compress: false,
            max_body_size: None,
            max_decompression_ratio: None,
            check_status: false,
            verbose: false,
            generate_completion: None,
        };
        assert_eq!(detect_method(&cli), "GET");
    }

    #[test]
    fn detect_method_body_implies_post() {
        let cli = Cli {
            method: None,
            url: "http://example.com".to_owned(),
            header: vec![],
            query: vec![],
            form: vec![],
            file: vec![],
            body: Some("data".to_owned()),
            body_file: None,
            json: None,
            output: None,
            download: false,
            no_clobber: false,
            include: false,
            headers_only: false,
            no_body: false,
            json_output: false,
            ndjson: false,
            base64: false,
            timeout: None,
            connect_timeout: None,
            total_timeout: None,
            read_timeout: None,
            follow: true,
            no_follow: false,
            max_redirects: 20,
            no_downgrade: false,
            auth: None,
            bearer: None,
            cookie: vec![],
            cookie_jar: None,
            proxy: None,
            proxy_auth: None,
            no_proxy: None,
            no_verify: false,
            pqc: None,
            cacert: None,
            cert: None,
            key: None,
            retry: None,
            retry_delay: None,
            http1: false,
            http2: false,
            http3: false,
            no_compress: false,
            max_body_size: None,
            max_decompression_ratio: None,
            check_status: false,
            verbose: false,
            generate_completion: None,
        };
        assert_eq!(detect_method(&cli), "POST");
    }

    #[test]
    fn detect_method_explicit() {
        let cli = Cli {
            method: Some("PUT".to_owned()),
            url: "http://example.com".to_owned(),
            header: vec![],
            query: vec![],
            form: vec![],
            file: vec![],
            body: None,
            body_file: None,
            json: None,
            output: None,
            download: false,
            no_clobber: false,
            include: false,
            headers_only: false,
            no_body: false,
            json_output: false,
            ndjson: false,
            base64: false,
            timeout: None,
            connect_timeout: None,
            total_timeout: None,
            read_timeout: None,
            follow: true,
            no_follow: false,
            max_redirects: 20,
            no_downgrade: false,
            auth: None,
            bearer: None,
            cookie: vec![],
            cookie_jar: None,
            proxy: None,
            proxy_auth: None,
            no_proxy: None,
            no_verify: false,
            pqc: None,
            cacert: None,
            cert: None,
            key: None,
            retry: None,
            retry_delay: None,
            http1: false,
            http2: false,
            http3: false,
            no_compress: false,
            max_body_size: None,
            max_decompression_ratio: None,
            check_status: false,
            verbose: false,
            generate_completion: None,
        };
        assert_eq!(detect_method(&cli), "PUT");
    }

    #[test]
    fn version_string_works() {
        assert_eq!(version_string(http::Version::HTTP_11), "1.1");
        assert_eq!(version_string(http::Version::HTTP_10), "1.0");
        assert_eq!(version_string(http::Version::HTTP_2), "2");
        assert_eq!(version_string(http::Version::HTTP_3), "3");
    }

    #[test]
    fn exit_code_mapping() {
        use eggfetch_core::Error;

        assert_eq!(
            map_error_to_exit_code(&Error::InvalidUrl("test".into())),
            EXIT_USAGE
        );
        assert_eq!(
            map_error_to_exit_code(&Error::Connect("test".into())),
            EXIT_CONNECT
        );
        assert_eq!(
            map_error_to_exit_code(&Error::Timeout {
                phase: eggfetch_core::TimeoutPhase::Read,
                elapsed: Duration::from_secs(5),
            }),
            EXIT_TIMEOUT
        );
        assert_eq!(
            map_error_to_exit_code(&Error::Protocol("test".into())),
            EXIT_PROTOCOL
        );
        assert_eq!(
            map_error_to_exit_code(&Error::Tls("test".into())),
            EXIT_CONNECT
        );
        assert_eq!(
            map_error_to_exit_code(&Error::Io(std::sync::Arc::new(std::io::Error::other(
                "test"
            )))),
            EXIT_IO
        );
        assert_eq!(
            map_error_to_exit_code(&Error::DecodedBodyTooLarge),
            EXIT_PROTOCOL
        );
        assert_eq!(
            map_error_to_exit_code(&Error::InvalidProxyUrl("test".into())),
            EXIT_USAGE
        );
        assert_eq!(
            map_error_to_exit_code(&Error::ProxyConnect("test".into())),
            EXIT_CONNECT
        );
    }

    #[test]
    fn unknown_error_mapping_uses_types_not_substrings() {
        // HTTP error statuses map to EXIT_STATUS via the typed error,
        // not via the word "status" in the message.
        let status: anyhow::Error = StatusError(500).into();
        assert_eq!(map_unknown_error_to_exit_code(&status), EXIT_STATUS);

        // Wrapped I/O errors map to EXIT_IO even with context messages
        // that mention neither "usage" nor "parse".
        let io: anyhow::Error = anyhow::Error::new(std::io::Error::other("boom"))
            .context("failed to create output file: /tmp/x");
        assert_eq!(map_unknown_error_to_exit_code(&io), EXIT_IO);

        // A decoy message containing "status" must not mis-map to
        // EXIT_STATUS; unknown errors default to EXIT_USAGE.
        let decoy = anyhow::anyhow!("status report unavailable");
        assert_eq!(map_unknown_error_to_exit_code(&decoy), EXIT_USAGE);

        // Usage errors keep EXIT_USAGE.
        let usage = anyhow::anyhow!("--http1, --http2, and --http3 are mutually exclusive");
        assert_eq!(map_unknown_error_to_exit_code(&usage), EXIT_USAGE);
    }

    #[test]
    fn is_secret_header_detection() {
        assert!(is_secret_header("authorization"));
        assert!(is_secret_header("Authorization"));
        assert!(is_secret_header("proxy-authorization"));
        assert!(is_secret_header("cookie"));
        assert!(is_secret_header("Cookie"));
        assert!(is_secret_header("set-cookie"));
        assert!(!is_secret_header("content-type"));
        assert!(!is_secret_header("host"));
    }

    #[test]
    fn format_header_value_redaction() {
        assert_eq!(
            format_header_value("authorization", "Bearer secret123", true),
            "Bearer <redacted>"
        );
        assert_eq!(
            format_header_value("authorization", "Basic dXNlcjpwYXNz", true),
            "Basic <redacted>"
        );
        assert_eq!(
            format_header_value("cookie", "session=abc123", true),
            "<redacted>"
        );
        assert_eq!(
            format_header_value("content-type", "application/json", true),
            "application/json"
        );
        assert_eq!(
            format_header_value("authorization", "Bearer secret123", false),
            "Bearer secret123"
        );
    }

    #[test]
    fn base64_encode_works() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn follow_default_behavior() {
        let cli = Cli {
            method: None,
            url: "http://example.com".to_owned(),
            header: vec![],
            query: vec![],
            form: vec![],
            file: vec![],
            body: None,
            body_file: None,
            json: None,
            output: None,
            download: false,
            no_clobber: false,
            include: false,
            headers_only: false,
            no_body: false,
            json_output: false,
            ndjson: false,
            base64: false,
            timeout: None,
            connect_timeout: None,
            total_timeout: None,
            read_timeout: None,
            follow: true,
            no_follow: false,
            max_redirects: 20,
            no_downgrade: false,
            auth: None,
            bearer: None,
            cookie: vec![],
            cookie_jar: None,
            proxy: None,
            proxy_auth: None,
            no_proxy: None,
            no_verify: false,
            pqc: None,
            cacert: None,
            cert: None,
            key: None,
            retry: None,
            retry_delay: None,
            http1: false,
            http2: false,
            http3: false,
            no_compress: false,
            max_body_size: None,
            max_decompression_ratio: None,
            check_status: false,
            verbose: false,
            generate_completion: None,
        };
        let follow = cli.follow && !cli.no_follow;
        assert!(follow, "default should follow redirects");
    }

    #[test]
    fn no_follow_overrides_follow() {
        // Parser-level: `--no-follow` must be accepted (it previously
        // conflicted with the `--follow` default and always errored).
        let cli = Cli::try_parse_from(["eggfetch", "http://example.com", "--no-follow"]).unwrap();
        assert!(cli.no_follow);
        let follow = cli.follow && !cli.no_follow;
        assert!(!follow, "--no-follow should override --follow");
    }

    #[test]
    fn max_decompression_ratio_rejects_invalid_values() {
        for value in ["0", "-1", "NaN", "inf", "not-a-number"] {
            assert!(
                Cli::try_parse_from([
                    "eggfetch",
                    "http://example.com",
                    "--max-decompression-ratio",
                    value,
                ])
                .is_err(),
                "expected {value} to be rejected"
            );
        }
        let cli = Cli::try_parse_from([
            "eggfetch",
            "http://example.com",
            "--max-decompression-ratio",
            "2.5",
        ])
        .unwrap();
        assert_eq!(cli.max_decompression_ratio, Some(2.5));
    }

    #[tokio::test]
    async fn cookie_jar_file_is_loaded_before_cookie_entries() {
        let dir = tempfile::tempdir().unwrap();
        let jar_path = dir.path().join("cookies.txt");
        std::fs::write(&jar_path, "from_jar=jar_value\nshared=jar_value\n").unwrap();
        let cli = Cli::try_parse_from([
            "eggfetch",
            "http://example.com",
            "--cookie-jar",
            jar_path.to_str().unwrap(),
            "--cookie",
            "from_cli=cli_value",
            "--cookie",
            "shared=cli_value",
        ])
        .unwrap();
        let jar = build_cookie_jar(&cli).await.unwrap().unwrap();
        let by_name: std::collections::HashMap<_, _> = jar
            .all_cookies()
            .into_iter()
            .map(|c| (c.name().to_owned(), c.value().to_owned()))
            .collect();
        assert_eq!(by_name.len(), 3);
        assert_eq!(
            by_name.get("from_jar").map(String::as_str),
            Some("jar_value")
        );
        assert_eq!(
            by_name.get("from_cli").map(String::as_str),
            Some("cli_value")
        );
        assert_eq!(by_name.get("shared").map(String::as_str), Some("cli_value"));
    }

    #[test]
    fn safe_url_for_display_strips_secrets() {
        assert_eq!(
            output::safe_url_for_display("https://user:pass@example.com/path?token=abc#frag"),
            "https://example.com/path"
        );
        assert_eq!(
            output::safe_url_for_display("https://example.com/search?q=secret"),
            "https://example.com/search"
        );
        assert_eq!(
            output::safe_url_for_display("https://example.com/plain"),
            "https://example.com/plain"
        );
    }

    #[test]
    fn sanitize_filename_strips_path_components() {
        // A hostile Content-Disposition must not escape the output dir.
        assert_eq!(
            sanitize_filename("../../etc/passwd").as_deref(),
            Some("passwd")
        );
        assert_eq!(
            sanitize_filename("..\\..\\win\\secret").as_deref(),
            Some("secret")
        );
        assert_eq!(
            sanitize_filename("report.pdf").as_deref(),
            Some("report.pdf")
        );
    }

    #[test]
    fn sanitize_filename_rejects_dot_names() {
        assert_eq!(sanitize_filename(""), None);
        assert_eq!(sanitize_filename("."), None);
        assert_eq!(sanitize_filename(".."), None);
    }

    #[test]
    fn sanitize_filename_rejects_invalid_device_names_and_nul() {
        assert_eq!(sanitize_filename("report\0.txt"), None);
        assert_eq!(sanitize_filename("CON"), None);
        assert_eq!(sanitize_filename("con.txt"), None);
        assert_eq!(sanitize_filename("COM1.log"), None);
        assert_eq!(sanitize_filename("LPT9"), None);
        assert_eq!(sanitize_filename("COM10"), Some("COM10".to_owned()));
    }
}
mod args;
pub(crate) use args::{Cli, Shell};
mod errors;
pub(crate) use errors::{
    map_error_to_exit_code, map_unknown_error_to_exit_code, StatusError, EXIT_IO, EXIT_SUCCESS,
};
mod input;
pub(crate) use input::{
    detect_method, guess_mime, parse_file_part, parse_form, parse_header, parse_query,
    percent_encode, read_body_file,
};
mod output;
pub(crate) use output::{
    base64_encode, build_json_response, format_headers, is_binary_content_type,
    safe_url_for_display, version_string,
};
mod files;
pub(crate) use files::{create_output_file, derive_filename};
mod protocol;
pub(crate) use protocol::{require as require_capability, ProtocolCapability};
#[cfg(feature = "tracing")]
mod diagnostics;

#[cfg(test)]
use errors::{EXIT_CONNECT, EXIT_PROTOCOL, EXIT_STATUS, EXIT_TIMEOUT, EXIT_USAGE};
#[cfg(test)]
use files::sanitize_filename;
#[cfg(test)]
use output::{format_header_value, is_secret_header};
