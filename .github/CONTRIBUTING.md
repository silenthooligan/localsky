# Contributing to LocalSky

LocalSky combines a weather app, an irrigation planner, and device control. Changes should make those parts easier to understand and reliable on real installations.

## Report a problem

Use the [issue form](https://github.com/silenthooligan/localsky/issues/new/choose). Include the server version from `/api/v1/info`, installation type, relevant hardware, the action you took, and what happened.

For a failed request, include the status, error code, request ID, and timestamp. Review logs and diagnostics for credentials or personal information before posting. Report security vulnerabilities through the [private reporting process](SECURITY.md).

## Development setup

The repository's [CI workflow](workflows/ci.yml) is the reference for the tested toolchain and checks. Tool versions and verified downloads are recorded in [.github/build-tools.json](build-tools.json).

For local UI development, install Rust, the `wasm32-unknown-unknown` target, and the listed version of `cargo-leptos`. Then:

```bash
git clone https://github.com/silenthooligan/localsky.git
cd localsky/app
LOCALSKY_DEMO=1 cargo leptos watch --split
```

Use demo mode and isolated test data while developing. Keep a development instance disconnected from real irrigation controllers.

## Find the code

The program is in `app/`, the product guide in `docs/`, examples in `examples/`.

| Area | Directory |
|---|---|
| Watering math, rules, and catalogs | `app/crates/localsky-model/src/engine/` |
| Shared weather data and selection | `app/crates/localsky-model/src/weather/`, `app/src/live_weather/` |
| Weather adapters | `app/src/sources/` |
| Controller adapters | `app/src/controllers/` |
| Device contracts | `app/src/ports/` |
| Configuration | `app/crates/localsky-model/src/config/`, `app/src/config/`, `app/src/config_files/` |
| Database and migrations | `app/src/persistence/` |
| API | `app/src/api/` |
| Web app | `app/src/components/` |
| Product guide | `docs/src/` |

The program is two crates. `app/crates/localsky-model` holds what the page and the server both compute with: plain data and pure functions, without files, sockets, or a web framework. The rest is `src/`, and it names those modules by the same short path, `crate::engine`.

## Validate a change

Use checks appropriate to the changed behavior. Cargo runs in `app/`:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --no-default-features --features ssr --all-targets -- -D warnings
cargo test --workspace --locked --no-default-features --features ssr --tests
```

While you work on the watering math, `cargo test -p localsky-model --features ssr` compiles that crate alone.

UI changes also need the hydration build and browser checks. CI exercises supported native architectures and builds the production image; by hand that is `docker build -f app/Dockerfile .` at the top of the repository.

For documentation, regenerate the connector exports from the top of the repository:

```bash
python3 .github/scripts/build-doc-assets.py
python3 -m unittest discover -s .github/scripts -p 'test_doc_*.py' -v
```

A change of the API also changes `docs/src/openapi-full.json`, from which the pages under All routes are built. Describe a new route in `app/src/api/describe/routes.rs`. The test that finds the file out of date says how to refresh it.

The Documentation workflow builds the guide and checks links, accessibility, mobile layout, and API examples.

Keep displayed values intact: never split an identifier, separate a number from its unit, or truncate a value to fit a column. Let descriptions wrap and rows grow. In guide tables, use inline code for identifiers and `<span class="ls-value">12 mm</span>` for a number with its unit. If intact values exceed the available width, the table should scroll within the page and remain usable with a keyboard. Check narrow screens as well as desktop.

## Device and science changes

A weather adapter must report capabilities, timestamps, units, and unavailable readings accurately. A successful poll must not make an old observation appear fresh.

A controller adapter must distinguish command acceptance from reported state and support bounded shutoff behavior. Test failures and uncertain outcomes, not only successful requests.

Changes to plant, soil, or evapotranspiration calculations need a source for the method or coefficient and a test demonstrating the intended behavior. Distinguish a published method from a locally chosen default.

## Open a pull request

Describe the problem, the resulting behavior, and the checks you ran. Keep the scope reviewable. Include screenshots for visible changes and migration notes when stored data or API responses change.

Product prose should be direct and specific. Explain what works, what a user should do next, and any relevant limit without marketing claims the implementation cannot support.

[Release automation](RELEASING.md) · [Code of conduct](CODE_OF_CONDUCT.md)
