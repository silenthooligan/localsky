# Multi-stage build for the Leptos full-stack weather app.
# Stage layout (BuildKit):
#   toolchain -> src -> gate     (CI quality gate: fmt/clippy/test/hydrate)
#                    -> builder  (release SSR binary + WASM bundle + docs)
#   toolchain -> manifests -> dependencies  (the public build only)
#   runtime (void-base) ships only the binary, site/, hash.txt, docs.
#
# CI runs `docker build -f app/Dockerfile --target gate .` BEFORE the release build, so the
# gate and the image build share the toolchain layers AND the two BuildKit
# cache mounts below (cargo registry + target). On a warm runner neither
# job re-downloads a toolchain or recompiles dependencies; only this crate
# rebuilds. The cache lives in the runner daemon's BuildKit state; the
# workflow prunes it back to a budget after each build.

# The tag names the compiler for a reader; the digest decides what is built with.
# rust-toolchain.toml names the same version, and the release tool tests fail
# when the two differ.
FROM rust:1.97.1-slim-trixie@sha256:5c6f46a6e4472ab1ca7ba7d494e6677f2f219ebc02f32025d3986f057635ec9c AS toolchain

RUN apt-get update && apt-get install -y \
        curl wget build-essential \
    && rm -rf /var/lib/apt/lists/*

# cargo-binstall for fast cargo-leptos install (avoids OOM on source build).
# Arch-aware: the build runs natively on both amd64 and arm64 runners, so
# the bootstrap binary must match the build machine.
#
# Supply-chain pin: fetch a SPECIFIC release, never /latest/download. An
# unpinned /latest meant the bootstrap binary could change under us between
# builds (a silent supply-chain surface on a tool we run with full build-time
# privileges). Its checksum is compared before anything is unpacked, so a
# replaced file under the same version stops the build. Bump the version and
# both checksums together.
ARG CARGO_BINSTALL_VERSION=v1.20.0
ARG CARGO_BINSTALL_SHA256_X86_64=4d7875788d0505547c220d2b02d3619aac0dd19b7033eba7005a8d09ff1dc433
ARG CARGO_BINSTALL_SHA256_AARCH64=3e85b6bbdf971806562ea4070bb4bdae8591fb7bcc2e0f4ea693f40c4ab92159
RUN arch="$(uname -m)" \
    && case "$arch" in \
         x86_64) sha256="$CARGO_BINSTALL_SHA256_X86_64" ;; \
         aarch64) sha256="$CARGO_BINSTALL_SHA256_AARCH64" ;; \
         *) echo "no cargo-binstall checksum for $arch" >&2; exit 1 ;; \
       esac \
    && wget -q "https://github.com/cargo-bins/cargo-binstall/releases/download/${CARGO_BINSTALL_VERSION}/cargo-binstall-${arch}-unknown-linux-musl.tgz" \
    && echo "$sha256  cargo-binstall-${arch}-unknown-linux-musl.tgz" | sha256sum -c - \
    && tar -xf "cargo-binstall-${arch}-unknown-linux-musl.tgz" \
    && cp cargo-binstall /usr/local/cargo/bin \
    && rm "cargo-binstall-${arch}-unknown-linux-musl.tgz" cargo-binstall

# cargo-leptos and mdbook by exact version, the ones .github/build-tools.json
# names: a range let the same commit be built with another tool a week later.
# The public build refuses a recipe that differs from the manifest. Bump
# cargo-leptos deliberately, with the tools it calls (wasm-opt, sass) in mind.
RUN cargo binstall cargo-leptos --version "=0.3.14" -y
# mdbook builds the bundled documentation (docs/ -> docs/book) that the
# server serves same-origin at /docs. The version must suit docs/book.toml
# (mdbook >= 0.5). binstall fetches the prebuilt release binary, no source
# compile.
RUN cargo binstall mdbook --version "=0.5.4" -y

# The folders stand as in the repository: the program in /build/app, the guide beside it.
WORKDIR /build/app
# The WASM target, clippy and rustfmt, as rust-toolchain.toml lists them. When
# that file names another version than the image holds, rustup downloads a second
# compiler; the count stops the build then.
COPY app/rust-toolchain.toml ./
RUN rustup toolchain install --no-self-update \
    && rustup show active-toolchain \
    && rustup toolchain list \
    && test "$(rustup toolchain list | wc -l)" -eq 1

# Pin the dart-sass version cargo-leptos pulls. 1.86.0's binary
# bundle ships a broken extracted dart launcher (`dart: not found`)
# in current builds; 1.99.0 has a working one. Cargo-leptos itself
# nudged toward this version in its install warning.
ENV LEPTOS_SASS_VERSION=1.99.0

# ── Sources (shared by gate + builder) ──
FROM toolchain AS src
# Copy Cargo.lock so the build is reproducible. Without it, cargo would
# re-resolve every transitive on every build; a tachys 0.2.x patch with a
# hydration regression once shipped this way and the WASM panicked on
# first paint. Pinning the lockfile keeps SSR + WASM on the exact set the
# repo was tested with.
COPY app/Cargo.toml app/Cargo.lock ./
COPY app/crates ./crates
COPY app/src ./src
COPY app/style ./style
COPY app/public ./public
# Documentation sources for the in-app /docs server (rendered in builder).
COPY docs /build/docs

# ── Quality gate (CI: docker build -f app/Dockerfile --target gate .) ──
# fmt + clippy + the ssr test suite + the hydrate/wasm check, all against the
# same cache mounts the release build uses, so the whole gate runs warm. One
# RUN so a failure stops the build with that step's output.
#
# The `touch` comes first for a reason. Every pull request and `main` compile
# in this one target mount, and cargo decides from file times whether its
# build output is current. Unchanged sources come out of the layer cache with
# the file times of the day that layer was built, so after another branch
# compiled here, cargo would take that branch's library as current for this
# tree: a gate could then fail for correct code, or pass without testing its
# own. With new file times the crate is always rebuilt from the tree in front
# of it. Dependencies stay cached.
#
# /tmp is memory here: each test opens its own throwaway database there, and
# SQLite waits for the disk at every commit.
#
# No debugging data: with it each test program weighs 1 GB, and nobody reads
# it. A failed test still names its file and line. Cargo removes nothing from
# the build folder, so its test half starts over once it is past 40 GB.
FROM src AS gate
COPY app/tests ./tests
COPY README.md /build/
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/build/app/target,sharing=locked \
    --mount=type=tmpfs,target=/tmp,size=6g \
    export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 \
    && mkdir -p target/debug \
    && if [ "$(du -sm target/debug | cut -f1)" -gt 40000 ]; then rm -rf target/debug; fi \
    && find /build -path /build/app/target -prune -o -type f -exec touch {} + \
    && cargo fmt --all --check \
    && cargo clippy --workspace --no-default-features --features ssr --all-targets -- -D warnings \
    && INSTA_UPDATE=no cargo test --workspace --no-default-features --features ssr --tests --no-fail-fast \
    && cargo check --no-default-features --features hydrate --target wasm32-unknown-unknown \
    && echo gate-ok > /gate-ok

# ── A real ESPHome node (CI: docker build -f app/Dockerfile --target esphome-proof .) ──
# ESPHome's own firmware for a PC, built from tests/fixtures/esphome, and the
# ESPHome controller's test against it. No other stage uses these two, so they
# cost nothing in an ordinary build.
FROM python:3.13-slim-trixie@sha256:8ecf205d1da0963036b80808e1d91b2a92c6eb305ecf9e663b5b4934e33d0f1f AS esphome-node
RUN apt-get update && apt-get install -y build-essential git \
    && rm -rf /var/lib/apt/lists/*
RUN pip install --no-cache-dir esphome==2026.12.2
WORKDIR /nodes
COPY app/tests/fixtures/esphome ./
RUN esphome compile sprinkler.yaml && esphome compile plain.yaml \
    && esphome compile component.yaml \
    && mkdir /programs \
    && for node in sprinkler plain component; do \
        cp "$(find .esphome/build/$node -type f -name program | head -1)" /programs/$node || exit 1; \
    done

FROM src AS esphome-proof
COPY app/tests ./tests
COPY --from=esphome-node /programs /programs
ARG PROOF_RUN=by-hand
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/build/app/target,sharing=locked \
    find /build -path /build/app/target -prune -o -type f -exec touch {} + \
    && echo "run $PROOF_RUN" \
    && export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 \
    && ESPHOME_NODES=/programs cargo test --no-default-features --features ssr \
        --test esphome_node -- --ignored --nocapture

# ── Dependencies on their own (the public build only) ──
# GitHub starts every build on an empty machine, so the cache mounts below are
# empty there and all 580 crates were compiled each time. A layer does survive,
# in the layer cache. These two stages compile the dependencies, and nothing of
# this program, into one. .github/scripts/prepare-build-tools.py points the
# builder's two mounts at it for that build. In a plain `docker build` nothing
# refers to these stages, so BuildKit leaves them out and the mounts do the work.
#
# manifests: Cargo.lock and every Cargo.toml without the program's own version,
# and an empty program. The next stage copies the result, so a changed source line or a
# new LocalSky version leaves its layer valid; a changed dependency does not.
FROM toolchain AS manifests
COPY app/Cargo.toml app/Cargo.lock ./
COPY app/crates/localsky-model/Cargo.toml ./crates/localsky-model/
RUN sed -i '0,/^version = ".*"$/s//version = "0.0.0"/' Cargo.toml \
    && sed -i -E '/^name = "localsky(-model)?"$/{n;s/^version = ".*"$/version = "0.0.0"/}' Cargo.lock \
    && mkdir src crates/localsky-model/src \
    && touch src/lib.rs crates/localsky-model/src/lib.rs \
    && echo 'fn main() {}' > src/main.rs

# dependencies: the two cargo calls of `cargo leptos build --release --split`,
# on the empty program. Flags, profile, RUSTFLAGS and LEPTOS_OUTPUT_NAME (read
# by leptos_config while it compiles) must equal what cargo-leptos passes: cargo
# compiles a crate again when any of them differs. The release tool tests compare
# them with Cargo.toml; the trial in the release tools workflow counts what the
# real build compiles again.
FROM toolchain AS dependencies
COPY --from=manifests /build/app/ ./
RUN export LEPTOS_OUTPUT_NAME=localsky \
    && RUSTFLAGS=-Clink-args=--emit-relocs cargo build --locked --package=localsky --lib \
        --target-dir=/build/app/target/front --target=wasm32-unknown-unknown \
        --no-default-features --features=hydrate --profile=wasm-release \
    && cargo build --locked --package=localsky --bin=localsky \
        --no-default-features --features=ssr --release \
    && du -sh /build/app/target /usr/local/cargo/registry

# ── Release build ──
FROM src AS builder

# Commit sha for the service-worker cache namespace. option_env!("GIT_SHA")
# in src/sw.rs reads this at compile time so every deploy emits a byte-different
# /sw.js, which is what forces browsers to install the new SW and nuke the old
# caches (otherwise the SW version is a static "-dev" and clients freeze on
# stale WASM). Passed as a --build-arg by the CI build workflow. Lives in this
# stage only so the sha churn never touches the gate stage's layers.
ARG GIT_SHA=dev
ENV GIT_SHA=${GIT_SHA}

# NOTE (build memory): the front-end wasm-release compile (opt-level=z) peaks
# above 16GB and OOM-kills on an under-provisioned runner ("cannot allocate
# memory" / SIGKILL). CI pins this build to runner-210 (32GB); the wasm-release
# profile uses thin LTO + 16 codegen units to keep the peak in check. If this
# step starts OOM-ing again as the crate grows, raise the runner's RAM rather
# than lowering opt-level (which would balloon the PWA bundle).
#
# target/ is a cache mount: artifacts persist across builds (deps stay
# compiled; only this crate rebuilds), but nothing inside the mount is part
# of the image, so everything the runtime stage needs is copied OUT to
# /build/out in the same RUN. target/site is regenerated from scratch each
# build (cheap assembly) so stale content-hashed pkg files from earlier
# builds cannot accumulate in the cache and leak into the image.
#
# sharing=locked on the target mount (here and in the gate stage): two
# image builds on one runner (a main push and a release-candidate branch,
# 2026-10-24) ran this step at the same minute in the SAME cache dir.
# Cargo serializes compilation with its own lock, but the rm -rf above and
# cargo-leptos's asset hashing run outside it, so one build's cleanup
# deleted the other's freshly hashed pkg/localsky.<hash>.js mid-hash (a
# panic here) and the survivor shipped an image whose HTML named a file
# it did not contain (hydration never happened in the candidate's e2e).
# Locked pauses the second writer until the first RUN releases the mount.
#
# --precompress writes a brotli and a gzip copy beside every file of the app, at
# the best setting. The server hands those out as they are; compressing on each
# request had to use a fast setting and sent a third more.
#
# --split writes the seldom opened pages to a file of their own
# (src/other_pages.rs). The browser program does not start without it.
#
# The `touch` is here for the same reason as in the gate stage. This target
# mount keeps the output of earlier builds, and the sources can come out of
# the layer cache with file times older than that output: a pull request's
# gate may have built this very layer before the previous commit was
# compiled. cargo would then keep the previous commit's browser bundle and
# ship it beside the new server. The server half is rebuilt on every commit
# anyway (it reads GIT_SHA), so the cost is one compile of the browser bundle.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/build/app/target,sharing=locked \
    rm -rf target/site \
    && find /build -path /build/app/target -prune -o -type f -exec touch {} + \
    && cargo leptos build --release --split --precompress \
    && mkdir -p /build/out \
    && cp target/release/localsky /build/out/localsky \
    && cp -r target/site /build/out/site \
    && HASHTXT="$(find /build/app/target -name hash.txt -print -quit)" \
    && test -n "$HASHTXT" \
    && echo "hash.txt found at: $HASHTXT" \
    && cp "$HASHTXT" /build/out/hash.txt \
    && echo "=== hash.txt contents ===" && cat /build/out/hash.txt

# Render the bundled docs AFTER the app build so a docs change alone does
# not invalidate the (slow) cargo build layer above. Output lands in
# /build/docs/book and is copied into the site root in the runtime stage.
# The {{LOCALSKY_VERSION}} token in docs/src is substituted from Cargo.toml
# first, so the docs banner always tracks the exact version being built
# (introduction.md used to carry a hand-bumped literal that went stale).
RUN VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2) \
    && API_VERSION=$(grep -m1 'pub const API_VERSION' src/api/info.rs | cut -d'"' -f2) \
    && DB_MIGRATIONS=$(ls src/persistence/migrations/M*.sql | wc -l | tr -d ' ') \
    && SKIP_RULES=$(grep -c '^        ($' crates/localsky-model/src/gates_catalog.rs) \
    && grep -rl '{{LOCALSKY_' ../docs/src \
       | xargs -r sed -i \
           -e "s/{{LOCALSKY_VERSION}}/${VERSION}/g" \
           -e "s/{{LOCALSKY_API_VERSION}}/${API_VERSION}/g" \
           -e "s/{{LOCALSKY_DB_MIGRATIONS}}/${DB_MIGRATIONS}/g" \
           -e "s/{{LOCALSKY_SKIP_RULES}}/${SKIP_RULES}/g" \
    && mdbook build ../docs

# ── Runtime ──
# By digest: the same commit starts from the same base. Dependency updates move
# the digest when Debian rebuilds the image.
FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979

# ca-certificates for outbound HTTPS, curl for the
# healthcheck, tzdata for local-time rendering, and gosu for the
# fix-perms-then-drop entrypoint (docker-entrypoint.sh chowns /data and /keys
# as root, then drops to 10001:10001). The uid:10001 app user is created here
# (the public base has no pre-baked app user).
# The upgrade stays although the base is pinned: it pulls Debian security fixes
# the base has not been rebuilt with yet. Without it the trivy gate fails on OS
# packages whose fixed versions already sit in the security repo. So the base is
# fixed and its packages may be newer, never older.
RUN apt-get update && apt-get upgrade -y --no-install-recommends \
    && apt-get install -y --no-install-recommends \
        ca-certificates curl tzdata gosu \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 10001 --user-group --no-create-home --shell /usr/sbin/nologin localsky

WORKDIR /app
# Artifacts are staged at /build/out by the builder stage: its target dir is a
# BuildKit cache mount, so nothing under /build/target exists in the image
# layers at COPY time. These paths MUST track the internal Dockerfile's
# runtime-stage COPYs.
COPY --from=builder --chown=10001:10001 /build/out/localsky /app/localsky
COPY --from=builder --chown=10001:10001 /build/out/site /app/site
# hash.txt MUST sit next to the binary, leptos reads it from
# current_exe().parent()/hash.txt to map /pkg names to their hashed forms.
COPY --from=builder --chown=10001:10001 /build/out/hash.txt /app/hash.txt
# Bundled documentation, served same-origin at /docs (LEPTOS_SITE_ROOT=
# "site" -> /app/site, the docs ServeDir roots at <site_root>/docs).
# Placed after the site COPY so it lands inside the served static root.
COPY --from=builder --chown=10001:10001 /build/docs/book /app/site/docs

# /data and /keys are volume mounts. The entrypoint chowns them to the app uid
# at startup and drops to the non-root user, so any volume shape (fresh bind
# mount, named volume, or an upgrade from a root-owned volume) just works with
# no operator action.
RUN mkdir -p /data /keys && chown -R 10001:10001 /data /keys

ENV LEPTOS_SITE_ADDR="0.0.0.0:8090"
ENV LEPTOS_SITE_ROOT="site"
# Emit content-hashed /pkg URLs (reads /app/hash.txt). No compile-time fallback
# in leptos_config, must be set here or names go hashless and 404 the hashed
# files on disk.
ENV LEPTOS_HASH_FILES="true"
ENV RUST_LOG="info"

# Fix-perms-then-drop: the container starts as root, the entrypoint chowns the
# writable mounts, then gosu-drops to uid 10001 to run the app unprivileged.
# No USER directive here on purpose; the entrypoint owns the privilege drop.
COPY app/docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
RUN chmod +x /usr/local/bin/docker-entrypoint.sh
ENTRYPOINT ["/usr/local/bin/docker-entrypoint.sh"]
EXPOSE 8090
EXPOSE 50222/udp

# /api/v1/info is the cheapest stable endpoint; returns service +
# api_version metadata. start-period gives the SSR boot + initial source
# warmup time before the first failure counts.
HEALTHCHECK --interval=30s --timeout=5s --start-period=30s --retries=3 \
    CMD curl --fail --silent --show-error --max-time 4 \
        http://127.0.0.1:8090/api/v1/info > /dev/null || exit 1

CMD ["/app/localsky"]
