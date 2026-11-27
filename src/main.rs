//! MCP server for a personal Discord account. See the README.

mod serve;

use std::{
    io::{BufRead, IsTerminal},
    sync::Arc,
};

use anyhow::{Context, Result, bail};
use discord_client::{Discord, clear_profile_login, data_dir, is_auth_error, local_inbox};
use discord_mcp_server::{DiscordServer, InboxTools};
use rmcp::{ServiceExt, transport::stdio};
use tracing_subscriber::EnvFilter;

const USAGE: &str = "discord-mcp - MCP server for your Discord account

Usage:
  discord-mcp                 Run the MCP server on stdio
  discord-mcp serve           Serve MCP to local clients on http://127.0.0.1:8765/mcp
  discord-mcp login           Log in by scanning a QR code with the Discord mobile app
  discord-mcp login --token   Log in with a token read from stdin
  discord-mcp login --password  Log in with email or phone, password, and MFA if requested
  discord-mcp handoff         Write a single-use login handoff to a pipe
  discord-mcp login --handoff   Read a same-IP login handoff from stdin
  discord-mcp login --one-time  Log in with a one-time ticket from Discord
  discord-mcp logout          Remove the stored token from the OS keychain
  discord-mcp logout --revoke Revoke the active Discord session and remove its saved token
  discord-mcp sessions        List active Discord authentication sessions
  discord-mcp sessions logout HASH...  Revoke the listed sessions
  discord-mcp status          Show who is logged in
  discord-mcp inbox list      List local account databases
  discord-mcp inbox info ID   Inspect the selected local inbox
  discord-mcp inbox export ID NEW_FILE  Export an offline SQLite snapshot
  discord-mcp inbox delete ID  Delete the selected offline inbox database
  discord-mcp --version       Print the version
  discord-mcp help            Show this help

The token is kept in the OS keychain. DISCORD_TOKEN overrides it.
Set DISCORD_MCP_LOGIN_PORT to use a fixed loopback port for SSH forwarding of the QR page.
Use --profile NAME before the command to select a keychain login.
DISCORD_MCP_PROFILE sets its default (otherwise default).
DISCORD_MCP_GATEWAY_VERSION selects 9 (default) or 10.
DISCORD_MCP_GATEWAY_ENCODING selects json (default) or etf.
DISCORD_MCP_GATEWAY_COMPRESSION selects zlib-stream (default), zlib-payload or none.
DISCORD_MCP_GATEWAY_TIMEOUT_SECS sets the handshake and READY wait (default 20).
DISCORD_MCP_MENTION_WAIT_SECS sets the mention resolution wait (default 5).
DISCORD_MCP_GATEWAY_LARGE_THRESHOLD sets the large guild cutoff (25 to 250 members).
DISCORD_MCP_GATEWAY_MAX_BACKOFF_SECS caps reconnect backoff (default 60).
DISCORD_MCP_SERVE_PORT sets the serve port (default 8765); clients send the
  bearer token from DISCORD_MCP_DATA_DIR/serve.token.
Logs go to stderr; set RUST_LOG (e.g. discord_mcp=info) for more.

Opt-in inbox (local store of unread state, history and mentions):
  DISCORD_MCP_INBOX=1         Add discord_inbox, discord_inbox_history and discord_inbox_search
  DISCORD_MCP_INBOX_REPLY=1   Also add discord_inbox_reply
  DISCORD_MCP_DATA_DIR=<dir>  Where inbox databases and Gateway writer leases live";

#[tokio::main]
async fn main() -> Result<()> {
    // stdout carries MCP JSON-RPC, so logs must go to stderr.
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()))
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();

    let (profile, args) = match args.as_slice() {
        ["--profile", name, args @ ..] if !name.is_empty() => (Some(*name), args),
        ["--profile", ..] => bail!("--profile requires a name"),
        args => (None, args),
    };
    let client = || Discord::from_profile(profile);
    match args {
        [] => {
            let discord = Arc::new(client()?);
            let inbox = InboxTools {
                reads: env_flag("DISCORD_MCP_INBOX"),
                reply: env_flag("DISCORD_MCP_INBOX_REPLY"),
            };
            if inbox.reads {
                discord.enable_inbox(data_dir()?);
            }
            discord.start_gateway();
            let name = env!("CARGO_PKG_NAME");
            DiscordServer::new(discord, name, env!("CARGO_PKG_VERSION"), inbox)
                .serve(stdio())
                .await?
                .waiting()
                .await?;
        }
        ["serve"] => {
            let discord = Arc::new(client()?);
            let inbox = InboxTools {
                reads: env_flag("DISCORD_MCP_INBOX"),
                reply: env_flag("DISCORD_MCP_INBOX_REPLY"),
            };
            if inbox.reads {
                discord.enable_inbox(data_dir()?);
            }
            discord.start_gateway();
            serve::run(discord, inbox).await?;
        }
        ["login"] => {
            let username = client()?.login_terminal().await?;
            println!("Logged in as {username}.");
        }
        ["login", "--token"] => {
            let discord = Discord::for_keychain_login(profile)?;
            let token = prompt("Discord token", true)?;
            let username = discord.login_with_token(&token).await?;
            println!("Logged in as {username}.");
        }
        ["login", "--password"] => {
            let discord = Discord::for_keychain_login(profile)?;
            let login = prompt("Email or phone number", false)?;
            let password = prompt("Discord password", true)?;
            let username = discord
                .login_with_password(&login, &password, prompt)
                .await?;
            println!("Logged in as {username}.");
        }
        ["handoff"] => {
            if std::io::stdout().is_terminal() {
                bail!("pipe the single-use handoff to the receiving client");
            }
            println!("{}", client()?.create_login_handoff().await?);
        }
        ["login", "--handoff"] => {
            let discord = Discord::for_keychain_login(profile)?;
            let handoff = prompt("Login handoff", true)?;
            let username = discord.login_with_handoff(&handoff).await?;
            println!("Logged in as {username}.");
        }
        ["login", "--one-time"] => {
            let discord = Discord::for_keychain_login(profile)?;
            let ticket = prompt("One-time login ticket", true)?;
            let username = discord.login_with_ticket(&ticket).await?;
            println!("Logged in as {username}.");
        }
        ["logout"] => {
            clear_profile_login(profile)?;
            println!("Stored token removed. A DISCORD_TOKEN override stays active until unset.");
        }
        ["logout", "--revoke"] => {
            client()?.revoke_login().await?;
            println!("Session revoked. Unset DISCORD_TOKEN if it supplied the credential.");
        }
        ["sessions"] => println!("{}", client()?.auth_sessions().await?),
        ["sessions", "logout", hashes @ ..] => {
            client()?.revoke_sessions_with_mfa(hashes, prompt).await?;
            println!("Revoked {} sessions.", hashes.len());
        }
        ["inbox", "list"] => {
            for account in local_inbox::accounts(&data_dir()?)? {
                println!("{account}");
            }
        }
        ["inbox", "info", id] => println!("{}", local_inbox::inspect(&data_dir()?, id.parse()?)?),
        ["inbox", "export", id, path] => {
            local_inbox::export(&data_dir()?, id.parse()?, std::path::Path::new(path))?;
            println!("Exported account {id} to {path}.");
        }
        ["inbox", "delete", id] => {
            local_inbox::delete(&data_dir()?, id.parse()?)?;
            println!("Deleted the local inbox for account {id}.");
        }
        ["-V" | "--version"] => println!("discord-mcp {}", env!("CARGO_PKG_VERSION")),
        ["status"] => match client()?.whoami().await {
            Ok(user) => println!("Logged in as {} (id {}).", user.username, user.id),
            Err(e) if is_auth_error(&e) => {
                println!("Not logged in: {e}. Use discord-mcp login or replace DISCORD_TOKEN.");
            }
            Err(e) => return Err(e).context("could not verify Discord login status"),
        },
        ["-h" | "--help" | "help"] => println!("{USAGE}"),
        _ => bail!("unknown arguments\n\n{USAGE}"),
    }
    Ok(())
}

/// Keep secrets out of argv, history and terminal echo. Redirected stdin uses
/// the same line format on all platforms and preserves spaces in passwords.
fn prompt(label: &str, secret: bool) -> Result<String> {
    eprintln!("{label}:");
    let mut value = String::new();
    if secret && std::io::stdin().is_terminal() {
        use std::process::{Command, Stdio};

        #[cfg(unix)]
        let mut cmd = {
            let mut cmd = Command::new("/bin/bash");
            cmd.args([
                "--noprofile",
                "--norc",
                "-c",
                r#"IFS= read -rs value && printf '%s' "$value""#,
            ]);
            cmd
        };
        #[cfg(windows)]
        let mut cmd = {
            let mut cmd = Command::new("powershell.exe");
            cmd.args(["-NoProfile", "-Command", "[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false); [Console]::Write([Net.NetworkCredential]::new('', (Read-Host -AsSecureString)).Password)"]);
            cmd
        };
        let output = cmd.stdin(Stdio::inherit()).stderr(Stdio::inherit()).output()
            .context("could not open hidden input; a credential provider can also pipe the input on stdin")?;
        eprintln!();
        if !output.status.success() {
            bail!("input cancelled");
        }
        return Ok(String::from_utf8(output.stdout)?);
    }
    if std::io::stdin().lock().read_line(&mut value)? == 0 {
        bail!("input ended while reading {label}");
    }
    Ok(value.trim_end_matches(['\r', '\n']).to_owned())
}

fn env_flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| matches!(v.as_str(), "1" | "true" | "yes"))
}
