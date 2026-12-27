//! CLI-клиент LumaRust: тонкий клиент, шлющий запросы через daemon IPC.

use clap::{Parser, Subcommand};
use lumarust_daemon::ipc;
use lumarust_daemon::protocol::{Request, Response};
use monitor_core::models::ConnectionType;

#[derive(Parser)]
#[command(
    name = "lumarust",
    version,
    about = "LumaRust — управление яркостью мониторов"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Список мониторов с текущей яркостью.
    List,
    /// Прочитать яркость монитора.
    Get { id: String },
    /// Установить яркость (0..=100).
    Set { id: String, value: u8 },
    /// Относительная подстройка яркости (например, `-10` или `+10`).
    Offset {
        id: String,
        #[arg(allow_hyphen_values = true)]
        delta: i16,
    },
    /// Прочитать произвольный VCP-код (decimal или hex, например `18` или `0x12`).
    VcpGet { id: String, code: String },
    /// Установить произвольный VCP-код (decimal или hex, например `18` или `0x12`).
    VcpSet { id: String, code: String, value: u8 },
    /// Установить яркость встроенной панели (WMI).
    Panel { value: u8 },
    /// Аварийный сброс программного затемнения (скрыть оверлеи, восстановить gamma LUT).
    Reset,
    /// Проверить живость daemon.
    Ping,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let req = match cli.cmd {
        Cmd::List => Request::List,
        Cmd::Get { id } => Request::Get { id },
        Cmd::Set { id, value } => Request::Set { id, value },
        Cmd::Offset { id, delta } => Request::Offset { id, delta },
        Cmd::VcpGet { id, code } => Request::VcpGet {
            id,
            code: parse_vcp(&code)?,
        },
        Cmd::VcpSet { id, code, value } => Request::VcpSet {
            id,
            code: parse_vcp(&code)?,
            value,
        },
        Cmd::Panel { value } => Request::Panel { value },
        Cmd::Reset => Request::ResetSoftware,
        Cmd::Ping => Request::Ping,
    };

    let resp = ipc::request(&req).await?;
    print_response(&resp)?;
    Ok(())
}

fn print_response(resp: &Response) -> anyhow::Result<()> {
    match resp {
        Response::Pong => println!("pong"),
        Response::Monitors { monitors } => {
            for m in monitors {
                println!(
                    "{:>3}%  [{:<3}]  {}",
                    m.current_brightness,
                    conn_tag(&m.connection),
                    m.name
                );
                println!("       id: {}", m.id);
            }
        }
        Response::Brightness { value } => println!("{}%", value),
        Response::Vcp { code, value } => println!("VCP 0x{:02X} = {}", code, value),
        Response::Ok => println!("OK"),
        Response::Err { message } => {
            eprintln!("error: {message}");
            std::process::exit(1);
        }
    }
    Ok(())
}

/// Разобрать VCP-код: `0x10`/`0X10` (hex) либо decimal (`16`).
fn parse_vcp(s: &str) -> anyhow::Result<u8> {
    let s = s.trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Ok(u8::from_str_radix(hex, 16)?)
    } else {
        Ok(s.parse::<u8>()?)
    }
}

fn conn_tag(c: &ConnectionType) -> &'static str {
    match c {
        ConnectionType::DdcCi => "DDC",
        ConnectionType::Wmi => "WMI",
        ConnectionType::SdrWhiteLevel => "HDR",
        ConnectionType::Overlay => "SW",
    }
}
