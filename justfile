default:
    @just --list

# auto-enable private integrations when symlinks are in place
# The `private` feature enables the private workflow integrations defined in `hub-private`.
# Without it, only the public integrations defined in `hub` are shown.
# The `media` feature compiles the home laptop's media investigation module, which only
# exists where `just setup-private home-laptop` linked it.
_features := if path_exists("ui/tui/src/investigations/media.rs") == "true" { "--features private,hub-tui/media" } else if path_exists("clients/src/private") == "true" { "--features private" } else { "" }
# hub-daemon has `private` but not `media`, and cargo refuses another package's feature when
# building one package with -p, so the daemon gets only the part of _features it has.
_daemon_features := if path_exists("clients/src/private") == "true" { "--features private" } else { "" }

# Every recipe that runs hub from source uses the `dev` profile, so development
# never writes the database the installed hub reads. Override per invocation
# with `HUB_PROFILE=default just tui`. The installed binaries get `default` by
# not having this set — a login shell does not export it and launchd never
# inherits one. See docs/decisions/024-hub-state-is-per-profile.md
export HUB_PROFILE := env_var_or_default("HUB_PROFILE", "dev")

check:
    @cargo run -q -p scripts -- check-prek-hooks
    taplo fmt
    taplo check
    cargo fmt
    cargo clippy --fix --all-targets --allow-dirty --allow-staged {{_features}} -- -D warnings
    @just lint

build:
    cargo build {{_features}}

install:
    # The hub CLI is not installed: it is a stub with no subcommands (decision 010).
    cargo install --path ui/tui {{_features}}
    cargo install --path daemon {{_daemon_features}}
    @cargo run -q -p scripts -- daemon restart-if-running

cli:
    cargo run -p hub-cli

tui:
    cargo run -p hub-tui {{_features}}

# tmux on the TUI loop's own server, named after this checkout (see AGENTS.md, "The loop")
[positional-arguments]
@qa-tmux *ARGS:
    tmux -L "qa-$(printf %s '{{justfile_directory()}}' | cksum | cut -d ' ' -f 1)" "$@"

# refresh the cache with nobody present, every 15 minutes. `just daemon --once` runs one
# pass and exits; `just daemon --interval 20s` changes the period
daemon *ARGS:
    cargo run -p hub-daemon {{_daemon_features}} -- {{ARGS}}

# Opt-in per device, and needs `just install` first. See daemon/README.md
# run the installed hub-daemon under launchd for the `default` profile, now and at every login
daemon-start:
    @cargo run -q -p scripts -- daemon start

# stop the launchd daemon until the next login
daemon-stop:
    @cargo run -q -p scripts -- daemon stop

# restart the launchd daemon, such as after editing hub.toml
daemon-restart:
    @cargo run -q -p scripts -- daemon restart

# stop the launchd daemon and remove its LaunchAgent, so it no longer starts at login
daemon-uninstall:
    @cargo run -q -p scripts -- daemon uninstall

# follow the launchd daemon's log: startup lines, startup errors and one line per pass
daemon-logs:
    @cargo run -q -p scripts -- daemon logs

# a proxy address nothing listens on, so every request sent through it is refused
_unreachable_proxy := "http://127.0.0.1:9"
# 1Password's domains, which go around that proxy so `op read` still resolves credentials
_credential_hosts := ".1password.com,.1password.ca,.1password.eu,.1passwordservices.com,.1passwordusercontent.com"

# e.g. `just sources-unreachable daemon --once` or `just sources-unreachable tui`
# run another recipe with every source hub asks unreachable and 1Password still reachable
sources-unreachable +ARGS:
    HTTPS_PROXY={{_unreachable_proxy}} HTTP_PROXY={{_unreachable_proxy}} \
    https_proxy={{_unreachable_proxy}} http_proxy={{_unreachable_proxy}} \
    NO_PROXY={{_credential_hosts}} no_proxy={{_credential_hosts}} \
    {{just_executable()}} --justfile {{justfile()}} {{ARGS}}

db:
    @echo "opening ~/.hub/$HUB_PROFILE/hub.db"
    uvx visidata ~/.hub/"$HUB_PROFILE"/hub.db

_require-nextest:
    @cargo nextest --version > /dev/null 2>&1 || (echo "error: cargo-nextest not installed — run: cargo install cargo-nextest --locked" && exit 1)

# Clears what a git hook exports, such as GIT_DIR on a push from a worktree, so tests that build
# throwaway repositories cannot write to this one. See scripts/src/repo_state/test_isolation.rs
test: _require-nextest
    unset $(git rev-parse --local-env-vars) && cargo nextest run {{_features}}

test-update: _require-nextest
    unset $(git rev-parse --local-env-vars) && INSTA_UPDATE=always cargo nextest run {{_features}}

_require-mutants:
    @cargo mutants --version > /dev/null 2>&1 || (echo "error: cargo-mutants not installed — run: cargo install cargo-mutants --locked" && exit 1)

mutants: _require-mutants
    cargo mutants {{_features}}

# clippy with warnings as errors, in every private-module configuration this checkout can build
lint:
    @cargo run -q -p scripts -- lint-configurations

fmt:
    cargo fmt
    taplo fmt

clean:
    cargo clean

# install the cargo tools the checks and hooks run, then the git hooks (run once per clone)
setup:
    cargo install cargo-nextest cargo-audit cargo-deny --locked
    prek install

# wire hub-private into this repo (run once per device after cloning hub-private)
# DEVICE must match a file in hub-private/devices/<device>.toml
setup-private DEVICE HUB_PRIVATE_PATH="../hub-private":
    cargo run -q -p scripts -- setup-private {{DEVICE}} {{HUB_PRIVATE_PATH}}
