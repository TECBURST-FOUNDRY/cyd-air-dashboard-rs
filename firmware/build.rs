fn main() {
    defaults::generate();
    linker_be_nice();
    check_xtensa_linker_available();
    // make sure linkall.x is the last linker script (otherwise might cause problems with flip-link)
    println!("cargo:rustc-link-arg=-Tlinkall.x");
}

#[cfg(unix)]
fn check_xtensa_linker_available() {
    println!("cargo:rerun-if-env-changed=PATH");

    let target = std::env::var("TARGET").unwrap_or_default();
    println!(
        "cargo:rerun-if-env-changed={}",
        cargo_linker_env_var(&target)
    );

    let linker = xtensa_linker(&target);

    let error = match std::process::Command::new(&linker)
        .arg("--version")
        .output()
    {
        Ok(_) => return,
        Err(error) => error,
    };

    let export_file = std::env::var("HOME")
        .map(|home| format!("{home}/export-esp.sh"))
        .unwrap_or_else(|_| "$HOME/export-esp.sh".to_string());

    panic!(
        "Xtensa linker `{linker}` was not found in PATH or could not be executed: {error}.\n\n\
         Xtensa targets on Unix require espup's environment export file to be sourced before building.\n\
         Try: `source {export_file}`\n\n\
         If the export file does not exist, run `espup install` first.\n\
         For more details, see:\n\
         https://github.com/esp-rs/espup?tab=readme-ov-file#environment-variables-setup"
    );
}

#[cfg(not(unix))]
fn check_xtensa_linker_available() {}

#[cfg(unix)]
fn xtensa_linker(target: &str) -> String {
    if let Some(linker) = cargo_configured_linker(target) {
        return linker;
    }

    target
        .strip_prefix("xtensa-")
        .and_then(|target| target.strip_suffix("-none-elf"))
        .map(|chip| format!("xtensa-{chip}-elf-gcc"))
        .unwrap_or_else(|| "xtensa-esp32-elf-gcc".to_string())
}

#[cfg(unix)]
fn cargo_configured_linker(target: &str) -> Option<String> {
    std::env::var(cargo_linker_env_var(target)).ok()
}

#[cfg(unix)]
fn cargo_linker_env_var(target: &str) -> String {
    let target = target.replace('-', "_").to_ascii_uppercase();
    format!("CARGO_TARGET_{target}_LINKER")
}

fn linker_be_nice() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() > 1 {
        let kind = &args[1];
        let what = &args[2];

        match kind.as_str() {
            "undefined-symbol" => match what.as_str() {
                "_stack_start" => {
                    eprintln!();
                    eprintln!("💡 Is the linker script `linkall.x` missing?");
                    eprintln!();
                }
                what if what.starts_with("esp_rtos_") => {
                    eprintln!();
                    eprintln!(
                        "💡 `esp-radio` has no scheduler enabled. Make sure you have initialized `esp-rtos` or provided an external scheduler."
                    );
                    eprintln!();
                }
                "free"
                | "malloc"
                | "calloc"
                | "get_free_internal_heap_size"
                | "malloc_internal"
                | "realloc_internal"
                | "calloc_internal"
                | "free_internal" => {
                    eprintln!();
                    eprintln!(
                        "💡 Did you forget the `esp-alloc` dependency or didn't enable the `compat` feature on it?"
                    );
                    eprintln!();
                }
                _ => (),
            },
            // we don't have anything helpful for "missing-lib" yet
            _ => {
                std::process::exit(1);
            }
        }

        std::process::exit(0);
    }

    println!(
        "cargo:rustc-link-arg=-Wl,--error-handling-script={}",
        std::env::current_exe().unwrap().display()
    );
}

/// Turns the optional `config.toml` into `$OUT_DIR/defaults.rs`: the
/// settings a freshly flashed device starts with. Values are checked here;
/// error messages name the key (or line and column), never the value (it may
/// be a secret).
mod defaults {
    use std::{env, fmt::Write, fs, path::Path};

    const FILE: &str = "config.toml";

    pub fn generate() {
        println!("cargo:rerun-if-changed={FILE}");
        let doc: toml::Table = if Path::new(FILE).exists() {
            let text = fs::read_to_string(FILE).unwrap_or_else(|e| panic!("{FILE}: {e}"));
            text.parse().unwrap_or_else(|e: toml::de::Error| {
                // Never print the error itself: it quotes the offending line,
                // which can be a `password = ...` line.
                match e.span() {
                    Some(span) => {
                        let before = &text[..span.start.min(text.len())];
                        let line = before.matches('\n').count() + 1;
                        let column =
                            before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
                        panic!("{FILE}: not valid TOML at line {line}, column {column}")
                    }
                    None => panic!("{FILE}: not valid TOML"),
                }
            })
        } else {
            println!(
                "cargo:warning=firmware/{FILE} missing: the device starts unconfigured and opens its setup hotspot"
            );
            toml::Table::new()
        };

        let mut out = String::from(concat!(
            "#[allow(unused_mut, clippy::let_and_return, reason = \"depends on config.toml\")]\n",
            "pub fn settings() -> Settings {\n    let mut s = Settings::default();\n",
        ));
        for net in doc
            .get("wifi")
            .and_then(|w| w.as_array())
            .into_iter()
            .flatten()
        {
            let ssid = string(Some(net), "wifi.ssid", "ssid", 32).unwrap_or_default();
            let password = string(Some(net), "wifi.password", "password", 64).unwrap_or_default();
            assert!(!ssid.is_empty(), "{FILE}: wifi.ssid is empty");
            writeln!(out, "    network(&mut s, {ssid:?}, {password:?});").unwrap();
        }
        let weather = doc.get("weather");
        if let Some(key) = string(weather, "weather.api_key", "api_key", 64) {
            writeln!(out, "    s.owm_key = text({key:?});").unwrap();
        }
        if let Some(loc) = doc.get("location") {
            let city = string(Some(loc), "location.city", "city", 32).unwrap_or_default();
            let lat = float(Some(loc), "location.latitude", "latitude", -90.0, 90.0);
            let lon = float(Some(loc), "location.longitude", "longitude", -180.0, 180.0);
            match (city.is_empty(), lat, lon) {
                (false, Some(lat), Some(lon)) => writeln!(
                    out,
                    "    s.location = Location::Fixed {{ city: text({city:?}), latitude: {lat:?}, longitude: {lon:?} }};"
                )
                .unwrap(),
                _ => panic!("{FILE}: [location] needs city, latitude and longitude (or leave it out)"),
            }
        }
        let display = doc.get("display");
        match string(display, "display.language", "language", 2).as_deref() {
            None | Some("en") => {}
            Some("de") => out.push_str("    s.lang = Lang::De;\n"),
            Some(_) => panic!("{FILE}: display.language is \"en\" or \"de\""),
        }
        if let Some(tz) = string(display, "display.timezone", "timezone", 64) {
            writeln!(out, "    s.timezone = text({tz:?});").unwrap();
        }
        if let Some(v) = int(display, "display.brightness", "brightness", 5, 100) {
            writeln!(out, "    s.brightness = {v};").unwrap();
        }
        if let Some(v) = int(
            display,
            "display.night_brightness",
            "night_brightness",
            0,
            100,
        ) {
            writeln!(out, "    s.night_brightness = {v};").unwrap();
        }
        if let Some(v) = float(
            doc.get("sensor"),
            "sensor.temperature_offset",
            "temperature_offset",
            -20.0,
            20.0,
        ) {
            writeln!(out, "    s.temp_offset = {v:?};").unwrap();
        }
        let alarm = doc.get("alarm");
        if let Some(v) = boolean(alarm, "alarm.buzzer", "buzzer") {
            writeln!(out, "    s.buzzer = {v};").unwrap();
        }
        if let Some(v) = boolean(alarm, "alarm.touch_click", "touch_click") {
            writeln!(out, "    s.touch_click = {v};").unwrap();
        }
        if let Some(v) = int(alarm, "alarm.quiet_from", "quiet_from", 0, 23) {
            writeln!(out, "    s.quiet_from = {v};").unwrap();
        }
        if let Some(v) = int(alarm, "alarm.quiet_to", "quiet_to", 0, 23) {
            writeln!(out, "    s.quiet_to = {v};").unwrap();
        }
        let influx = doc.get("influxdb");
        for (key, cap, field) in [
            ("url", 96, "url"),
            ("org", 32, "org"),
            ("bucket", 32, "bucket"),
            ("token", 128, "token"),
        ] {
            if let Some(v) = string(influx, &format!("influxdb.{key}"), key, cap) {
                writeln!(out, "    s.influx.{field} = text({v:?});").unwrap();
            }
        }
        out.push_str("    s\n}\n");
        let dest = Path::new(&env::var("OUT_DIR").unwrap()).join("defaults.rs");
        fs::write(dest, out).unwrap();
    }

    fn string(table: Option<&toml::Value>, name: &str, key: &str, max: usize) -> Option<String> {
        match table?.get(key)? {
            toml::Value::String(s) => {
                assert!(s.len() <= max, "{FILE}: {name} is longer than {max} bytes");
                Some(s.clone())
            }
            _ => panic!("{FILE}: {name} must be a string"),
        }
    }

    fn int(table: Option<&toml::Value>, name: &str, key: &str, min: i64, max: i64) -> Option<i64> {
        match table?.get(key)? {
            toml::Value::Integer(v) if (min..=max).contains(v) => Some(*v),
            _ => panic!("{FILE}: {name} must be a whole number from {min} to {max}"),
        }
    }

    fn float(
        table: Option<&toml::Value>,
        name: &str,
        key: &str,
        min: f64,
        max: f64,
    ) -> Option<f32> {
        let v = match table?.get(key)? {
            toml::Value::Float(v) => *v,
            toml::Value::Integer(v) => *v as f64,
            _ => panic!("{FILE}: {name} must be a number"),
        };
        assert!(
            (min..=max).contains(&v),
            "{FILE}: {name} must be from {min} to {max}"
        );
        Some(v as f32)
    }

    fn boolean(table: Option<&toml::Value>, name: &str, key: &str) -> Option<bool> {
        match table?.get(key)? {
            toml::Value::Boolean(v) => Some(*v),
            _ => panic!("{FILE}: {name} must be true or false"),
        }
    }
}
