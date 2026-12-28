# Release automation

Pushing a version tag starts one `release` workflow:

1. Check the tag, source commit, Cargo version and changelog.
2. Run the complete CI matrix, including release-tool regression tests.
3. Build amd64 and arm64 images on native runners. Start each image with no
   network and temporary data, check health/pages/assets, then scan that exact
   image with Trivy.
4. Combine the verified image digests and promote GHCR
   and the configured Docker Hub mirror.
5. Publish the GitHub release. This job depends on all previous jobs succeeding.
6. Sign the digest of the published image as built by this workflow (`attest`).
   Nothing depends on this job: when it fails the run is red and the release
   stands. **Re-run failed jobs** signs it afterwards, within the 30 days the
   digest is kept.

PRs run the same native image builds, startup checks and scans without publishing.
Release candidates are pushed by digest with BuildKit provenance and a list of
the packages in the image (SBOM); version and Latest tags are created only after
both architectures pass their checks. The list names the Debian packages; the
Rust crates are in the tag's `app/Cargo.lock`. A build that is only loaded locally can hold
neither, so pull requests and rehearsals build without them: the first run that
shows both is a release.
No polling script waits for unrelated workflow runs. The release run contains
the checks and artifacts that authorized its publication.

What anybody can check afterwards, as the guide's install page says:

```sh
gh attestation verify oci://ghcr.io/silenthooligan/localsky:X.Y.Z --repo silenthooligan/localsky
docker buildx imagetools inspect ghcr.io/silenthooligan/localsky:X.Y.Z \
  --format '{{ range (index .SBOM "linux/amd64").SPDX.packages }}{{ .name }} {{ .versionInfo }}{{ println }}{{ end }}'
```

## Tool downloads

`.github/build-tools.json` pins wasm-bindgen, Binaryen and Dart Sass archives for
both architectures, along with the versions of cargo-leptos and mdBook. Before
compilation, the shared
`build-tools` action verifies the Cargo.lock wasm-bindgen version, downloads with
bounded retries and falls back to GitHub's asset API if the release URL fails.
Cached archives are checked against the committed SHA-256 on every use. A hash
mismatch fails the build. Executables are freshly extracted and version-checked.

The Docker build uses the normal `app/Dockerfile` with two generated,
build-only changes: the tool COPY/PATH addition, and the dependency layer below.
Runtime instructions and application sources are unchanged. The Dockerfile
installs cargo-leptos and mdBook at the exact versions the manifest names, and
checks cargo-binstall against a checksum before unpacking it. If the versions
differ or the insertion points change, preparation stops with an explicit error.
Update both architecture assets and checksums when upgrading tools or the
wasm-bindgen lockfile entry.

## The compiler

`app/rust-toolchain.toml` names the one compiler, its components and the WebAssembly
target. The workflows read it through `.github/actions/rust`; the Dockerfile
copies it and stops when it differs from the compiler in the builder image. The
release tool tests compare the file with the image's tag and refuse a version
written into a workflow. Move the image and the file together.

## The dependency layer

A build on GitHub starts on an empty machine. The Dockerfile's `dependencies`
stage compiles the dependencies without the program's sources or version, so its
layer is valid until `app/Cargo.toml`, `app/Cargo.lock`, the compiler or a tool changes.
`prepare-build-tools.py` points the builder's cargo folders at that layer. The
program itself is always compiled, with the same command.

GitHub lets a run read the layer cache of its own branch or tag and of `main`.
`docker.yml` therefore also runs on a push to `main`. A release that changes a
dependency compiles them all once per branch or tag.

## Cutting a version

```sh
python3 .github/scripts/cut-release.py X.Y.Z --check
python3 .github/scripts/cut-release.py X.Y.Z
```

It sets the version in `app/Cargo.toml`, `app/Cargo.lock` and the API reference, gives the
changelog's `[Unreleased]` section the version and today's date, updates the
readmes and the guide's exports, and prints what is left to do by hand. `--check`
changes nothing. It never commits, tags or publishes.

That section is the text of the GitHub release. Keep it to a few short lines under
**Added**, **Security** and **Fixed**, without the details; small fixes share one line.
The script refuses more than 130 words.

## Recovery

Use **Re-run failed jobs** on the release run. Successful jobs remain available;
image digest and validation artifacts are retained for 30 days. GitHub reruns
the original commit. Transient download/API errors are retried, but failed tests,
startup checks, hash validation and security scans still block publication.

For a fresh attempt of a tag that contains this workflow:

```sh
gh workflow run release.yml --ref vX.Y.Z
```

Dispatching a branch is rejected. Already-published releases are explicit no-ops:
no rebuild, image retagging, note replacement or Latest change. An older version
cannot move Latest backwards. Never move a published version tag to obtain newer
workflow code. Historical failed runs remain an accurate record; a later recovery
does not rewrite their results.

To exercise the whole dependency chain on a branch without publishing:

```sh
gh workflow run release.yml --ref main -f verify_only=true
```

Verification mode always runs the source and image checks, even if the package
version is already released. It disables image promotion and release creation.

No LocalSky version bump is needed for workflow-only maintenance.
