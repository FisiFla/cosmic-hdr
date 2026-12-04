//! power: switch output power state through zwlr_output_power_management_v1.
//!
//! Usage:
//!   power status
//!   power on [NAME]
//!   power off [NAME]
//!
//! Prints `<name> on|off` per output, using wl_output.name. `on` and `off` set
//! the mode of NAME, or of every output when NAME is omitted, and then print the
//! resulting state. Exit codes: 0 ok, 1 runtime failure or a `failed` output,
//! 2 bad arguments or a missing manager global or output.

use std::env;
use std::process;

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_output::{self, WlOutput}, wl_registry::WlRegistry};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols_wlr::output_power_management::v1::client::{
    zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1,
    zwlr_output_power_v1::{self, Mode, ZwlrOutputPowerV1},
};

const USAGE: &str = "usage: power status | power on [NAME] | power off [NAME]";

#[derive(Clone, Copy)]
enum Action {
    Status,
    On,
    Off,
}

struct Output {
    wl: WlOutput,
    name: Option<String>,
    power: Option<ZwlrOutputPowerV1>,
    /// Outer None: no mode event yet. Inner None: a mode value this client does not know.
    mode: Option<Option<Mode>>,
    failed: bool,
}

#[derive(Default)]
struct State {
    /// Indexed by the usize user data given to each object.
    outputs: Vec<Output>,
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &WlRegistry, _: <WlRegistry as Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<WlOutput, usize> for State {
    fn event(state: &mut Self, _: &WlOutput, event: wl_output::Event, index: &usize, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_output::Event::Name { name } = event {
            if let Some(out) = state.outputs.get_mut(*index) {
                out.name = Some(name);
            }
        }
    }
}

impl Dispatch<ZwlrOutputPowerManagerV1, ()> for State {
    fn event(_: &mut Self, _: &ZwlrOutputPowerManagerV1, _: <ZwlrOutputPowerManagerV1 as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<ZwlrOutputPowerV1, usize> for State {
    fn event(state: &mut Self, _: &ZwlrOutputPowerV1, event: zwlr_output_power_v1::Event, index: &usize, _: &Connection, _: &QueueHandle<Self>) {
        let Some(out) = state.outputs.get_mut(*index) else { return };
        match event {
            zwlr_output_power_v1::Event::Mode { mode } => out.mode = Some(mode.into_result().ok()),
            zwlr_output_power_v1::Event::Failed => out.failed = true,
            _ => {}
        }
    }
}

type Failure = (i32, String);

fn run(action: Action, target: Option<&str>) -> Result<i32, Failure> {
    let conn = Connection::connect_to_env().map_err(|e| (1, format!("cannot connect to Wayland display: {e}")))?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn).map_err(|e| (1, format!("registry: {e}")))?;
    let qh = queue.handle();
    let mut state = State::default();

    let manager: ZwlrOutputPowerManagerV1 = globals
        .bind(&qh, 1..=1, ())
        .map_err(|e| (2, format!("no zwlr_output_power_manager_v1 global: {e}")))?;

    // wl_output globals below version 4 have no name event, so they are skipped.
    let wl_outputs: Vec<(u32, u32)> = globals.contents().with_list(|list| {
        list.iter()
            .filter(|global| global.interface == "wl_output")
            .map(|global| (global.name, global.version))
            .collect()
    });
    for (global_name, version) in wl_outputs {
        if version < 4 {
            eprintln!("power: skipping wl_output global {global_name} (version {version} < 4, no name event)");
            continue;
        }
        let index = state.outputs.len();
        let wl: WlOutput = globals.registry().bind(global_name, 4, &qh, index);
        state.outputs.push(Output { wl, name: None, power: None, mode: None, failed: false });
    }

    queue.roundtrip(&mut state).map_err(|e| (1, format!("roundtrip: {e}")))?;
    if state.outputs.is_empty() {
        return Err((2, "no wl_output with version 4 to act on".into()));
    }
    let mut names = Vec::with_capacity(state.outputs.len());
    for out in &state.outputs {
        names.push(out.name.clone().ok_or_else(|| (1, "compositor sent no wl_output.name".to_string()))?);
    }

    // Targets are checked against names before any power object is created.
    let targets: Vec<usize> = match target {
        Some(wanted) => {
            let index = names.iter().position(|name| name == wanted).ok_or_else(|| {
                (2, format!("no output named {wanted} (have: {})", names.join(", ")))
            })?;
            vec![index]
        }
        None => (0..state.outputs.len()).collect(),
    };

    // Power objects for every output, so the status lines cover them all.
    for (index, out) in state.outputs.iter_mut().enumerate() {
        out.power = Some(manager.get_output_power(&out.wl, &qh, index));
    }
    queue.roundtrip(&mut state).map_err(|e| (1, format!("roundtrip: {e}")))?;

    let wanted_mode = match action {
        Action::Status => None,
        Action::On => Some(Mode::On),
        Action::Off => Some(Mode::Off),
    };
    if let Some(mode) = wanted_mode {
        for &index in &targets {
            if let Some(power) = &state.outputs[index].power {
                power.set_mode(mode);
            }
        }
        // The first roundtrip lets the compositor process the requests; the second
        // makes sure the resulting mode and failed events have arrived.
        queue.roundtrip(&mut state).map_err(|e| (1, format!("roundtrip: {e}")))?;
        queue.roundtrip(&mut state).map_err(|e| (1, format!("roundtrip: {e}")))?;
    }

    let mut code = 0;
    for (out, name) in state.outputs.iter().zip(&names) {
        if out.failed {
            println!("{name} failed");
            code = 1;
            continue;
        }
        match out.mode {
            Some(Some(Mode::On)) => println!("{name} on"),
            Some(Some(Mode::Off)) => println!("{name} off"),
            Some(None) => return Err((1, format!("{name}: unknown power mode"))),
            _ => return Err((1, format!("{name}: no mode event from compositor"))),
        }
    }
    Ok(code)
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    let (action, target) = match argv.as_slice() {
        ["status"] => (Action::Status, None),
        ["on"] => (Action::On, None),
        ["on", name] => (Action::On, Some(*name)),
        ["off"] => (Action::Off, None),
        ["off", name] => (Action::Off, Some(*name)),
        _ => {
            eprintln!("{USAGE}");
            process::exit(2);
        }
    };

    match run(action, target) {
        Ok(code) => process::exit(code),
        Err((code, msg)) => {
            eprintln!("power: {msg}");
            process::exit(code);
        }
    }
}
