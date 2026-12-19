//! One dedicated same-user socket per terminal view. No reconnect, replay,
//! inventory polling or terminal process ownership here.
use super::{
    failure, send, Duration, Framed, LinesCodec, Request, StreamExt, UnixStream, Value, WRITE_WAIT,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::json;
use tokio::time::{timeout, Instant};
use vega_api::terminal::{valid_size, Attach, MAX_BYTES};
use vega_herdr::mux::{
    self,
    attachment::{Channel, Output, Update, View},
    TerminalId,
};
use vega_herdr::Failure;

type Socket = Framed<UnixStream, LinesCodec>;
const SUB: u64 = 7;

fn invalid(message: &str) -> Failure {
    Failure::new(
        "invalid_request",
        message,
        "check the terminal attachment parameters",
    )
}

fn unavailable() -> Failure {
    Failure::new(
        "terminal_unavailable",
        "cannot open a terminal stream",
        "check the local mux and reconnect",
    )
}

fn local(host: &str, address: &str) -> Result<TerminalId, Failure> {
    TerminalId::parse(address)
        .map(|id| id.local_on(host))
        .filter(|id| id.machine.is_none())
        .ok_or_else(|| invalid("use an exact terminal ID on its owning vegad"))
}

async fn open(host: &str, view: Attach) -> Result<Box<dyn Channel>, Failure> {
    if !valid_size(view.cols, view.rows) {
        return Err(invalid("invalid terminal size"));
    }
    let terminal = local(host, &view.terminal)?;
    let caller = view.caller.as_deref().map(|s| local(host, s)).transpose()?;
    if caller
        .as_ref()
        .is_some_and(|id| id == &terminal || id.backend != terminal.backend)
    {
        return Err(invalid(
            "caller must be a different local terminal on the same mux",
        ));
    }
    // Read the local config off this single-threaded endpoint's event loop.
    let pending = tokio::task::spawn_blocking(move || {
        if !vega_herdr::ui::api::enabled() {
            return Err(Failure::new(
                "ui_unavailable",
                "terminal attachment is disabled",
                "check this host's api.ui rollout",
            ));
        }
        let mux = mux::current()?;
        if terminal.backend != mux.backend() {
            return Err(Failure::new(
                "mux_unsupported",
                "terminal is not on the active mux",
                "use a terminal from local inventory",
            ));
        }
        Ok(mux.attach(View {
            terminal,
            caller,
            cols: view.cols,
            rows: view.rows,
            observe: view.observe,
        }))
    })
    .await
    .map_err(|_| unavailable())??;
    pending.await
}

fn reply(id: Value, error: Failure) -> Value {
    failure(id, &error.code, &error.message, &error.hint)
}

fn command(method: &str, params: &Value, observe: bool) -> Result<Update, Failure> {
    match method {
        "terminal.detach" => Ok(Update::Detach),
        "terminal.resize" | "terminal.input" if observe => Err(Failure::new(
            "read_only",
            "observer cannot type or resize",
            "detach and explicitly request interactive access",
        )),
        "terminal.resize" => {
            let dimension = |key: &str| {
                params[key]
                    .as_u64()
                    .and_then(|n| u16::try_from(n).ok())
                    .ok_or_else(|| invalid("invalid terminal size"))
            };
            let (cols, rows) = (dimension("cols")?, dimension("rows")?);
            if !valid_size(cols, rows) {
                return Err(invalid("invalid terminal size"));
            }
            Ok(Update::Resize(cols, rows))
        }
        "terminal.input" => {
            let bytes = params["bytes"]
                .as_str()
                .filter(|s| s.len() <= MAX_BYTES.div_ceil(3) * 4)
                .and_then(|s| STANDARD.decode(s).ok())
                .filter(|b| !b.is_empty() && b.len() <= MAX_BYTES)
                .ok_or_else(|| invalid("expected 1 to 16384 input bytes in standard base64"))?;
            Ok(Update::Input(bytes))
        }
        _ => Err(invalid(
            "a terminal stream accepts only input, resize and detach",
        )),
    }
}

async fn update(channel: &mut dyn Channel, op: Update) -> bool {
    matches!(timeout(WRITE_WAIT, channel.update(op)).await, Ok(Ok(())))
}

async fn event(io: &mut Socket, name: &str, data: Value) -> bool {
    send(io, json!({"event":name,"sub":SUB,"data":data})).await
}

async fn output(
    io: &mut Socket,
    channel: &mut dyn Channel,
    result: Result<Output, Failure>,
) -> bool {
    match result {
        Ok(Output::Bytes(bytes)) => {
            for part in bytes.chunks(MAX_BYTES) {
                if !event(
                    io,
                    "terminal.output",
                    json!({"bytes":STANDARD.encode(part)}),
                )
                .await
                {
                    return false;
                }
            }
            update(channel, Update::Consumed(bytes.len())).await
        }
        Ok(Output::Resize(cols, rows)) if valid_size(cols, rows) => {
            event(io, "terminal.resized", json!({"cols":cols,"rows":rows})).await
        }
        other => {
            let reason = if matches!(other, Ok(Output::Closed)) {
                "closed"
            } else {
                "disconnected"
            };
            event(io, "terminal.closed", json!({"reason":reason})).await;
            false
        }
    }
}

pub(super) async fn serve(io: &mut Socket, host: &str, id: Value, params: Value) {
    let Ok(view) = serde_json::from_value::<Attach>(params) else {
        send(
            io,
            reply(
                id,
                invalid("expected terminal, cols, rows, observe and optional caller"),
            ),
        )
        .await;
        return;
    };
    let observe = view.observe;
    let mut channel = match timeout(Duration::from_secs(5), open(host, view)).await {
        Ok(Ok(channel)) => channel,
        result => {
            let error = match result {
                Ok(Err(e)) => e,
                _ => unavailable(),
            };
            send(io, reply(id, error)).await;
            return;
        }
    };
    if !send(io, json!({"id":id,"result":{"sub":SUB,"observe":observe}})).await {
        return;
    }
    let mut partial = None;
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            result=channel.next() => {
                if !output(io,channel.as_mut(),result).await {return;}
            }
            frame=io.next() => {
                let Some(Ok(line))=frame else {return;};
                partial = None;
                let request = match serde_json::from_str::<Request>(&line) {
                    Ok(r) if (r.id.is_string() || r.id.is_number()) && r.params.is_object() => r,
                    _ => {
                        send(io,reply(Value::Null,invalid("invalid terminal request"))).await;
                        return;
                    }
                };
                let op = match command(&request.method,&request.params,observe) {
                    Ok(op) => op,
                    Err(error) => {
                        if !send(io,reply(request.id,error)).await {return;}
                        continue;
                    }
                };
                let detach = matches!(op, Update::Detach);
                if !update(channel.as_mut(),op).await {
                    send(io,reply(request.id,unavailable())).await;
                    return;
                }
                if !send(io,json!({"id":request.id,"result":{}})).await || detach {return;}
            }
            _=tick.tick() => {
                if !io.read_buffer().is_empty() && partial.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(5) {
                    return;
                }
            }
        }
    }
}
