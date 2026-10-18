fn main() {
    secrets::generate();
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
                what if what.starts_with("_defmt_") => {
                    eprintln!();
                    eprintln!(
                        "💡 `defmt` not found - make sure `defmt.x` is added as a linker script and you have included `use defmt_rtt as _;`"
                    );
                    eprintln!();
                }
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
                "embedded_test_linker_file_not_added_to_rustflags" => {
                    eprintln!();
                    eprintln!(
                        "💡 `embedded-test` not found - make sure `embedded-test.x` is added as a linker script for tests"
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

/// Turns `secrets.toml` (or, without it, the example with empty values)
/// into constants in `$OUT_DIR/secrets.rs`.
mod secrets {
    use std::{env, fmt::Write, fs, path::Path};

    pub fn generate() {
        println!("cargo:rerun-if-changed=secrets.toml");
        println!("cargo:rerun-if-changed=secrets.example.toml");
        let (file, real) = if Path::new("secrets.toml").exists() {
            ("secrets.toml", true)
        } else {
            println!(
                "cargo:warning=firmware/secrets.toml missing: building without WiFi (see secrets.example.toml)"
            );
            ("secrets.example.toml", false)
        };
        let text = fs::read_to_string(file).unwrap_or_else(|e| panic!("{file}: {e}"));
        let doc: toml::Table = text.parse().unwrap_or_else(|e| panic!("{file}: {e}"));

        let mut out = String::new();
        out.push_str("pub const WIFI: &[Network] = &[\n");
        if real {
            for net in doc
                .get("wifi")
                .and_then(|w| w.as_array())
                .into_iter()
                .flatten()
            {
                let ssid = string(net, "ssid", file);
                let password = string(net, "password", file);
                assert!(
                    !ssid.is_empty() && ssid.len() <= 32,
                    "{file}: an SSID has 1 to 32 bytes"
                );
                assert!(
                    password.len() <= 64,
                    "{file}: a WiFi password has at most 64 bytes"
                );
                writeln!(
                    out,
                    "    Network {{ ssid: {ssid:?}, password: {password:?} }},"
                )
                .unwrap();
            }
        }
        out.push_str("];\n");

        let owm = doc.get("openweathermap");
        let key = owm.map(|t| string(t, "api_key", file)).unwrap_or_default();
        writeln!(out, "pub const OPENWEATHERMAP_KEY: &str = {key:?};").unwrap();

        let influx = doc.get("influxdb");
        let get = |k| influx.map(|t| string(t, k, file)).unwrap_or_default();
        let (url, token) = (get("url"), get("token"));
        if token.is_empty() || !real {
            out.push_str("pub const INFLUXDB: Option<Influx> = None;\n");
        } else {
            let rest = url
                .strip_prefix("http://")
                .unwrap_or_else(|| panic!("{file}: influxdb.url must start with http:// (no TLS)"));
            let authority = rest.split('/').next().unwrap_or_default();
            let (host, port) = match authority.rsplit_once(':') {
                Some((h, p)) => (
                    h,
                    p.parse::<u16>()
                        .unwrap_or_else(|_| panic!("{file}: bad port in influxdb.url")),
                ),
                None => (authority, 80),
            };
            writeln!(
                out,
                "pub const INFLUXDB: Option<Influx> = Some(Influx {{ host: {host:?}, port: {port}, org: {:?}, bucket: {:?}, token: {token:?} }});",
                get("org"),
                get("bucket"),
            )
            .unwrap();
        }
        let dest = Path::new(&env::var("OUT_DIR").unwrap()).join("secrets.rs");
        fs::write(dest, out).unwrap();
    }

    fn string(v: &toml::Value, key: &str, file: &str) -> String {
        match v.get(key) {
            None => String::new(),
            Some(toml::Value::String(s)) => s.clone(),
            Some(_) => panic!("{file}: {key} must be a string"),
        }
    }
}
