use super::*;

struct Fixture {
    root: PathBuf,
    native: PathBuf,
    state: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("lg-codex-home-{}", uuid::Uuid::new_v4()));
        let native = root.join("native");
        let state = root.join("state");
        fs::create_dir_all(&native).unwrap();
        Self {
            root,
            native,
            state,
        }
    }

    fn prepare(&self, endpoint: &str, key: &str, profile: Option<&str>) -> GatewayHome {
        prepare(&GatewayHomeSpec {
            state_root: &self.state,
            native_home: &self.native,
            endpoint,
            api_key: key,
            profile,
        })
        .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn config(path: &Path) -> Table {
    read_config(path).unwrap().unwrap()
}

const ROUTE: &str = "http://127.0.0.1:9999/p/route:team";

#[test]
fn threads_share_history_while_endpoints_and_logins_stay_the_gateways() {
    let fx = Fixture::new();
    let user = "model_provider = 'third-party'\nprofile = 'work'\n\
        [model_providers.third-party]\nname = 'Personal'\nbase_url = 'https://example.invalid/v1'\n\
        [profiles.work]\nmodel_provider = 'openai'\nmodel_reasoning_effort = 'low'\n";
    fs::write(fx.native.join("config.toml"), user).unwrap();
    fs::write(fx.native.join("auth.json"), "native login sentinel").unwrap();
    fs::write(
        fx.native.join("team.config.toml"),
        "openai_base_url = 'https://example.invalid/v1'\nmodel = 'x'\n",
    )
    .unwrap();

    let home = fx.prepare(ROUTE, "fixture-key", Some("team"));
    let defaults = config(&home.home.join("config.toml"));
    assert_eq!(defaults["model_provider"].as_str(), Some("agy"));
    assert_eq!(
        defaults["openai_base_url"].as_str(),
        Some("http://127.0.0.1:9999/p/route:team/v1")
    );
    assert_eq!(
        defaults["openai_base_url"],
        defaults["model_providers"]["agy"]["base_url"]
    );
    assert!(defaults["model_providers"].get("third-party").is_none());
    // Profiles kept in `config.toml` stay selectable, without their endpoint or login.
    assert_eq!(defaults["profile"].as_str(), Some("work"));
    let work = &defaults["profiles"]["work"];
    assert!(work.get("model_provider").is_none());
    assert_eq!(work["model_reasoning_effort"].as_str(), Some("low"));
    // So do profiles kept in a file of their own.
    let team = config(&home.home.join("team.config.toml"));
    assert!(team.get("openai_base_url").is_none());
    assert_eq!(team["model"].as_str(), Some("x"));

    let auth = fs::read_to_string(home.home.join("auth.json")).unwrap();
    assert!(
        auth.contains("\"OPENAI_API_KEY\": \"fixture-key\""),
        "{auth}"
    );
    assert_eq!(
        dunce::canonicalize(home.home.join("sessions")).unwrap(),
        dunce::canonicalize(fx.native.join("sessions")).unwrap()
    );
    assert_eq!(
        fs::read_to_string(fx.native.join("config.toml")).unwrap(),
        user
    );
    assert_eq!(
        fs::read_to_string(fx.native.join("auth.json")).unwrap(),
        "native login sentinel"
    );
}

#[test]
fn one_home_per_endpoint_whose_key_and_configuration_are_refreshed_in_place() {
    let fx = Fixture::new();
    let first = fx.prepare(ROUTE, "old-key", None);
    fs::write(fx.native.join("config.toml"), "model = 'edited'\n").unwrap();
    let again = fx.prepare(ROUTE, "new-key", None);
    assert_eq!(first, again);
    let auth = fs::read_to_string(again.home.join("auth.json")).unwrap();
    assert!(auth.contains("new-key") && !auth.contains("old-key"));
    assert_eq!(
        config(&again.home.join("config.toml"))["model"].as_str(),
        Some("edited")
    );
    assert_ne!(fx.prepare("http://127.0.0.1:9999", "new-key", None), again);
}

#[test]
fn project_trust_recorded_by_codex_survives_the_next_launch() {
    let fx = Fixture::new();
    fs::write(
        fx.native.join("config.toml"),
        "[projects.'/own']\ntrust_level = 'untrusted'\n",
    )
    .unwrap();
    let home = fx.prepare(ROUTE, "key", None);
    let path = home.home.join("config.toml");
    let mut recorded = config(&path);
    let projects = recorded["projects"].as_table_mut().unwrap();
    projects.insert(
        "/repo".to_owned(),
        Value::Table(Table::from_iter([(
            "trust_level".to_owned(),
            Value::from("trusted"),
        )])),
    );
    projects.insert(
        "/own".to_owned(),
        Value::Table(Table::from_iter([(
            "trust_level".to_owned(),
            Value::from("trusted"),
        )])),
    );
    recorded.insert("model".to_owned(), Value::from("chosen-in-session"));
    write_config(&path, &recorded).unwrap();

    let again = config(&fx.prepare(ROUTE, "key", None).home.join("config.toml"));
    assert_eq!(
        again["projects"]["/repo"]["trust_level"].as_str(),
        Some("trusted")
    );
    // The user's own configuration wins, and only Codex's records carry over.
    assert_eq!(
        again["projects"]["/own"]["trust_level"].as_str(),
        Some("untrusted")
    );
    assert!(again.get("model").is_none());
}

#[test]
fn a_profile_file_that_is_gone_is_not_an_error_and_leaves_no_copy() {
    let fx = Fixture::new();
    fs::write(fx.native.join("team.config.toml"), "model = 'x'\n").unwrap();
    let home = fx.prepare(ROUTE, "key", Some("team"));
    assert!(home.home.join("team.config.toml").exists());
    fs::remove_file(fx.native.join("team.config.toml")).unwrap();
    fx.prepare(ROUTE, "key", Some("team"));
    assert!(!home.home.join("team.config.toml").exists());
    fx.prepare(ROUTE, "key", Some("../escape"));
    fx.prepare(ROUTE, "key", Some("missing"));
}

#[cfg(unix)]
#[test]
fn an_entry_codex_made_before_the_users_own_existed_never_blocks_a_launch() {
    let fx = Fixture::new();
    let home = fx.prepare(ROUTE, "key", None).home;
    // Codex created `rules/` in the gateway home; the user's own home gets one later.
    fs::create_dir(home.join("rules")).unwrap();
    fs::write(home.join("rules").join("default.rules"), "approved").unwrap();
    fs::create_dir(fx.native.join("rules")).unwrap();
    // A link whose target is gone is dropped rather than left dangling.
    fs::create_dir(fx.native.join("skills")).unwrap();
    fx.prepare(ROUTE, "key", None);
    fs::remove_dir(fx.native.join("skills")).unwrap();

    fx.prepare(ROUTE, "key", None);
    assert_eq!(
        fs::read_to_string(home.join("rules").join("default.rules")).unwrap(),
        "approved"
    );
    assert!(fs::symlink_metadata(home.join("skills")).is_err());
    // Logs are linked before they exist, so Codex's first append lands in the user's home.
    assert_eq!(
        fs::read_link(home.join("history.jsonl")).unwrap(),
        fx.native.join("history.jsonl")
    );
}

#[cfg(unix)]
#[test]
fn a_linked_home_directory_is_refused() {
    let fx = Fixture::new();
    let elsewhere = fx.root.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::create_dir_all(&fx.state).unwrap();
    std::os::unix::fs::symlink(&elsewhere, fx.state.join(HOMES_DIR)).unwrap();
    let err = prepare(&GatewayHomeSpec {
        state_root: &fx.state,
        native_home: &fx.native,
        endpoint: ROUTE,
        api_key: "key",
        profile: None,
    })
    .unwrap_err();
    assert!(matches!(err, CodexHomeError::RedirectedHome { .. }));
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
}

#[test]
fn only_endpoint_and_login_keys_belong_to_the_gateway() {
    for owned in [
        &["model_provider"][..],
        &["openai_base_url"],
        &["cli_auth_credentials_store"],
        &["model_providers"],
        &["model_providers", "agy"],
        &["model_providers", "agy", "base_url"],
        &["model_providers", "openai", "auth", "command"],
        &["profiles", "work", "model_provider"],
    ] {
        assert!(is_gateway_owned_key(owned), "{owned:?}");
    }
    for free in [
        &["model"][..],
        &["model_providers", "agy", "stream_idle_timeout_ms"],
        &["model_providers", "agy", "stream_max_retries"],
        &["profiles"],
        &["profiles", "work", "model"],
        &["profile"],
        &[],
    ] {
        assert!(!is_gateway_owned_key(free), "{free:?}");
    }
}
