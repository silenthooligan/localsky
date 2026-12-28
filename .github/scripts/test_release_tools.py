"""Regression tests for the failures that previously required manual releases."""
import contextlib
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import patch


def load(name, filename):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).with_name(filename))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


tools = load('build_tools', 'prepare-build-tools.py')
release = load('release', 'release.py')
cut = load('cut_release', 'cut-release.py')


def repository_file(name):
    return (tools.ROOT / name).read_text(encoding='utf-8')


def stage(recipe, start, end):
    return recipe.split(start)[1].split(end)[0]


class ToolDownloads(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.cache = Path(self.temp.name)
        self.payload = b'verified archive bytes'
        self.sha = hashlib.sha256(self.payload).hexdigest()
        self.tool = {'name': 'test', 'version': '1', 'repository': 'owner/repo', 'tag': 'v1',
                     'archives': {'aarch64': {'name': 'tool.tgz', 'asset_id': 7, 'sha256': self.sha}}}

    def test_504_recovers_through_asset_api(self):
        calls = []
        def fetch(url, output, *, asset_api):
            calls.append((url, asset_api))
            if not asset_api:
                output.write_bytes(b'incomplete')
                return 22, '504'
            output.write_bytes(self.payload)
            return 0, '200'
        path = tools.archive_for(self.tool, 'aarch64', self.cache, fetch)
        self.assertEqual(path.read_bytes(), self.payload)
        self.assertEqual([api for _, api in calls], [False, True])
        self.assertFalse(path.with_suffix('.partial').exists())

    def test_cache_is_rechecked_and_corruption_replaced(self):
        path = self.cache / (self.sha + '.tar.gz')
        path.write_bytes(b'corrupt cached bytes')
        def fetch(url, output, **kwargs):
            output.write_bytes(self.payload)
            return 0, '200'
        self.assertEqual(tools.archive_for(self.tool, 'aarch64', self.cache, fetch).read_bytes(), self.payload)
        def never_fetch(*args, **kwargs):
            self.fail('Verified cache should not need the network')
        self.assertEqual(tools.archive_for(self.tool, 'aarch64', self.cache, never_fetch), path)

    def test_successful_download_with_wrong_hash_is_rejected(self):
        def fetch(url, output, **kwargs):
            output.write_bytes(b'tampered')
            return 0, '200'
        with self.assertRaisesRegex(RuntimeError, 'checksum mismatch'):
            tools.archive_for(self.tool, 'aarch64', self.cache, fetch)
        self.assertEqual(list(self.cache.iterdir()), [])

    def test_all_failed_paths_report_tool_architecture_status_and_transport(self):
        def fetch(url, output, *, asset_api):
            return (22, '403') if asset_api else (28, '504')
        with self.assertRaisesRegex(RuntimeError, r'test 1 \(aarch64\).*HTTP 504, curl 28.*HTTP 403, curl 22'):
            tools.archive_for(self.tool, 'aarch64', self.cache, fetch)

    def test_lock_version_drift_stops_before_install(self):
        manifest = {'tools': [{'name': 'wasm-bindgen', 'version': '0.2.126'}]}
        with self.assertRaisesRegex(RuntimeError, 'update both architecture'):
            tools.validate_lock(manifest, {'package': [{'name': 'wasm-bindgen', 'version': '0.2.127'}]})

    def test_pinned_tools_match_the_real_lock_file(self):
        manifest = json.loads((tools.ROOT / '.github/build-tools.json').read_text(encoding='utf-8'))
        lock = tomllib.loads((tools.ROOT / 'app/Cargo.lock').read_text(encoding='utf-8'))
        pinned = {tool['name']: {tool['version']} for tool in manifest['tools']}
        locked = {}
        for package in lock['package']:
            if package['name'] in pinned:
                locked.setdefault(package['name'], set()).add(package['version'])
        self.assertIn('wasm-bindgen', locked)
        self.assertEqual({name: pinned[name] for name in locked}, locked)
        tools.validate_lock(manifest, lock)

    def test_actual_recipe_changes_only_tools_and_the_dependency_layer(self):
        manifest = json.loads((tools.ROOT / '.github/build-tools.json').read_text(encoding='utf-8'))
        original = (tools.ROOT / 'app/Dockerfile').read_text(encoding='utf-8')
        recipe = tools.docker_recipe(original, manifest)
        # Every build takes exactly the versions the manifest names, never a range.
        for tool, key in (('cargo-leptos', 'cargo_leptos'), ('mdbook', 'mdbook')):
            self.assertRegex(manifest[key], r'^\d+\.\d+\.\d+$')
            self.assertIn(f'RUN cargo binstall {tool} --version "={manifest[key]}" -y\n', recipe)
            with self.assertRaisesRegex(RuntimeError, f'does not install {tool}'):
                tools.docker_recipe(original, {**manifest, key: '9.9.9'})
        self.assertNotRegex(recipe, r'binstall \S+ --version "[^=]')
        self.assertIn('COPY .ci-tools /opt/localsky-build-tools', recipe)
        self.assertIn('/opt/localsky-build-tools/binaryen/bin', recipe)
        self.assertEqual(recipe.split('# ── Runtime ──')[1], original.split('# ── Runtime ──')[1])
        with self.assertRaisesRegex(RuntimeError, 'insertion points'):
            tools.docker_recipe(original.replace('LEPTOS_SASS_VERSION=1.99.0', 'LEPTOS_SASS_VERSION=2.0.0'), manifest)
        # Up to the builder only the two tool lines are new: the gate keeps its mounts.
        added = [line for line in recipe.split('\nFROM src AS builder\n')[0].splitlines(keepends=True)
                 if '/opt/localsky-build-tools' not in line]
        self.assertEqual(''.join(added), original.split('\nFROM src AS builder\n')[0])
        # In the builder only the two mounts differ.
        builder = stage(recipe, '\nFROM src AS builder\n', '# ── Runtime ──')
        self.assertNotIn('type=cache', builder.replace('cache mount', ''))
        for folder in ('/usr/local/cargo/registry', '/build/app/target'):
            self.assertIn(f'--mount=type=bind,from=dependencies,source={folder},target={folder},rw ', builder)
        for cache, layer in tools.CACHE_MOUNTS.items():
            builder = builder.replace(layer, cache)
        self.assertEqual(builder, stage(original, '\nFROM src AS builder\n', '# ── Runtime ──'))
        with self.assertRaisesRegex(RuntimeError, 'dependency layer'):
            tools.docker_recipe(original.replace('sharing=locked', 'sharing=shared'), manifest)

    def test_dependency_layer_compiles_what_cargo_leptos_asks_for(self):
        # cargo compiles a dependency again when one of these differs, and the
        # layer would then cost time and save none.
        recipe = re.sub(r'\\\n\s*', '', repository_file('app/Dockerfile'))
        layer = stage(recipe, '\nFROM toolchain AS dependencies\n', '\nFROM src AS builder\n')
        build = stage(recipe, '\nFROM src AS builder\n', '# ── Runtime ──')
        self.assertIn('cargo leptos build --release --split --precompress ', build)
        # Only the public build reads this stage, so a forgotten manifest would show there first.
        manifests = stage(recipe, '\nFROM toolchain AS manifests\n', '\nFROM toolchain AS dependencies\n')
        for name in cut.crates(repository_file('app/Cargo.toml'))[1:]:
            self.assertIn(f'\nCOPY app/crates/{name}/Cargo.toml ./crates/{name}/\n', manifests)
            self.assertRegex(manifests, rf'touch src/lib\.rs .*crates/{name}/src/lib\.rs')
        package = tomllib.loads(repository_file('app/Cargo.toml'))['package']
        leptos = package['metadata']['leptos']
        self.assertFalse(leptos['bin-default-features'] or leptos['lib-default-features'])
        self.assertFalse(leptos.get('always-erase-components', False))
        self.assertIn(f'export LEPTOS_OUTPUT_NAME={leptos["output-name"]} ', layer)
        self.assertIn(
            f'RUSTFLAGS=-Clink-args=--emit-relocs cargo build --locked --package={package["name"]} --lib '
            '--target-dir=/build/app/target/front --target=wasm32-unknown-unknown --no-default-features '
            f'--features={",".join(leptos["lib-features"])} --profile={leptos["lib-profile-release"]} ', layer)
        self.assertIn(
            f'&& cargo build --locked --package={package["name"]} --bin={package["name"]} '
            f'--no-default-features --features={",".join(leptos["bin-features"])} --release ', layer)

    def test_binstall_is_checked_before_it_is_unpacked(self):
        recipe = repository_file('app/Dockerfile')
        for arch in ('X86_64', 'AARCH64'):
            self.assertRegex(recipe, rf'\nARG CARGO_BINSTALL_SHA256_{arch}=[a-f0-9]{{64}}\n')
        self.assertLess(recipe.index('| sha256sum -c -'), recipe.index('tar -xf "cargo-binstall'))

    def test_public_base_is_pinned_by_digest(self):
        # The source tree writes the public runtime stage; the public tree has it.
        script = tools.ROOT / 'app/scripts/sanitize-for-public.sh'
        text = script.read_text(encoding='utf-8') if script.exists() else repository_file('app/Dockerfile')
        self.assertEqual(len(re.findall(r'^FROM debian:', text, re.M)), 1)
        self.assertRegex(text, r'(?m)^FROM debian:trixie-slim@sha256:[a-f0-9]{64}$')

    def test_credentials_are_only_sent_to_api_via_stdin(self):
        result = subprocess.CompletedProcess([], 22, '504', 'not printed')
        with patch.dict(os.environ, {'GH_TOKEN': 'ghs_test_secret'}), patch.object(tools.subprocess, 'run', return_value=result) as run:
            tools.download('https://github.com/owner/repo/releases/download/v1/file', self.cache / 'x')
            self.assertEqual(run.call_args.kwargs['input'], '')
            tools.download('https://api.github.com/repos/owner/repo/releases/assets/1', self.cache / 'x', asset_api=True)
            self.assertNotIn('ghs_test_secret', str(run.call_args.args))
            self.assertIn('ghs_test_secret', run.call_args.kwargs['input'])


def named_compilers(text):
    """Places in a workflow that name a compiler version, or a moving channel."""
    return re.findall(r"""toolchain:\s*['"]?(?:\d|stable|beta|nightly)[^\n]*"""
                      r"""|--default-toolchain\s+(?!none\b)[^\n]*"""
                      r"""|rustup\S*\s+(?:toolchain\s+install|default)\s+(?!-)[^\n]*"""
                      r"""|cargo\s+\+[^\n]*|(?<![\w/-])rust:\d[^\n]*""", text)


class Compiler(unittest.TestCase):
    def setUp(self):
        self.toolchain = tomllib.loads(repository_file('app/rust-toolchain.toml'))['toolchain']

    def test_the_file_and_the_builder_image_name_one_version(self):
        images = re.findall(r'^FROM rust:(\S+) AS toolchain$', repository_file('app/Dockerfile'), re.M)
        self.assertEqual(len(images), 1)
        found = re.fullmatch(r'(\d+\.\d+\.\d+)-slim-trixie@sha256:[a-f0-9]{64}', images[0])
        self.assertIsNotNone(found, images[0])
        self.assertEqual(found.group(1), self.toolchain['channel'],
                         'move the image in the Dockerfile and rust-toolchain.toml together')

    def test_no_workflow_names_a_version_of_its_own(self):
        found = {}
        # Every hosting service's folder, the ones that do not ship included.
        for pattern in ('.git*/workflows/*.yml', '.github/actions/*/action.yml'):
            for path in tools.ROOT.glob(pattern):
                text = path.read_text(encoding='utf-8')
                if named_compilers(text):
                    found[path.name] = named_compilers(text)
                if path.parent.name == 'workflows':
                    self.assertNotIn('dtolnay/rust-toolchain', text, path.name)
        self.assertEqual(found, {})
        self.assertIn('uses: ./.github/actions/rust\n', repository_file('.github/workflows/ci.yml'))

    def test_a_version_in_a_workflow_is_seen(self):
        for line in ("toolchain: '1.101.0'", 'toolchain: stable', '-y --default-toolchain stable --profile minimal',
                     '--default-toolchain "$RUST_TOOLCHAIN"', 'rustup toolchain install 1.100.1', 'cargo +nightly build',
                     'image: rust:1.101.0-slim'):
            self.assertEqual(len(named_compilers(line)), 1, line)
        for line in ('toolchain: ${{ steps.file.outputs.version }}', '-y --default-toolchain none',
                     '"$HOME/.cargo/bin/rustup" toolchain install --no-self-update'):
            self.assertEqual(named_compilers(line), [], line)

    def test_the_action_can_read_the_file_with_sed(self):
        text = repository_file('app/rust-toolchain.toml')
        self.assertEqual(re.findall(r'^channel = "(.*)"$', text, re.M), [self.toolchain['channel']])
        for name in ('components', 'targets'):
            values = re.findall(rf'^{name} = \[(.*)\]$', text, re.M)
            self.assertEqual([re.sub('[" ]', '', v).split(',') for v in values], [self.toolchain[name]])

    @unittest.skipIf(len(list(tools.ROOT.glob('.git*/workflows'))) == 1, 'the public tree sets up no dependency updates')
    def test_dependency_updates_find_both_pins(self):
        managers = json.loads(repository_file('renovate.json'))['customManagers']
        for manager, wanted in zip(managers, ({'currentValue': self.toolchain['channel']},
                                              {'depName': 'debian', 'currentValue': 'trixie-slim'}), strict=True):
            path = re.sub(r'^/\^|\$/$|\\', '', manager['managerFilePatterns'][0])
            pattern = manager['matchStrings'][0].replace('(?<', '(?P<')
            found = [m.groupdict() for m in re.finditer(pattern, repository_file(path))]
            self.assertEqual(len(found), 1, path)
            self.assertEqual({key: found[0][key] for key in wanted}, wanted)


class ReleaseCut(unittest.TestCase):
    FILES = {
        'app/Cargo.toml': '[workspace]\nmembers = ["crates/localsky-model"]\n\n'
                      '[workspace.package]\nversion = "1.2.4"\nedition = "2021"\n\n'
                      '[package]\nname = "localsky"\nversion.workspace = true\n\n'
                      '[dependencies.other]\nversion = "1.2.4"\n',
        'app/Cargo.lock': '[[package]]\nname = "aaa"\nversion = "1.2.4"\n\n[[package]]\nname = "localsky"\n'
                      'version = "1.2.4"\ndependencies = [\n "aaa",\n]\n\n[[package]]\n'
                      'name = "localsky-model"\nversion = "1.2.4"\n',
        'CHANGELOG.md': '# Changelog\n\n## [Unreleased]\n\n### Fixed\n\n- A thing.\n\n'
                        '## [1.2.4] - 2026-12-25\n\n- Before.\n',
        'README.md': '# Notes\n\n## 1.2.4 public release\n\nRuns ghcr.io/silenthooligan/localsky:1.2.4\n',
        'README.public.md': '# LocalSky\n\n**New in 1.2**\n\n- One.\n',
        'docs/assets/badges/release.svg': 'before\n',
        'docs/src/SUMMARY.md': '# Summary\n\n- [API](api.md)\n- [Start](start.md)\n',
        'docs/src/api.md': '# API\n\nLocalSky **1.2.4** uses response contract **2.9.0**. More.\n',
        'docs/src/start.md': 'Pin localsky:{{LOCALSKY_VERSION}}.\n',
        'app/src/api/info.rs': 'pub const API_VERSION: &str = "2.10.0";\n',
        'app/crates/localsky-model/src/gates_catalog.rs': '',
        'app/src/persistence/migrations/M001.sql': '',
    }

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        for name, text in self.FILES.items():
            self.put(name, text)
        (self.root / '.github/scripts').mkdir(parents=True)
        for script in ('build-doc-assets.py', 'doc_api_pages.py'):
            shutil.copy(Path(__file__).with_name(script), self.root / '.github/scripts')
        shutil.copy(tools.ROOT / 'docs/src/openapi-full.json', self.root / 'docs/src')

    def put(self, name, text):
        (self.root / name).parent.mkdir(parents=True, exist_ok=True)
        (self.root / name).write_text(text, encoding='utf-8', newline='\n')

    def get(self, name):
        return (self.root / name).read_text(encoding='utf-8')

    def run_cut(self, *argv):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = cut.main(list(argv), self.root)
        return code, out.getvalue() + err.getvalue()

    def snapshot(self):
        return {str(p): p.read_bytes() for p in self.root.rglob('*')
                if p.is_file() and '__pycache__' not in p.parts}

    def test_only_the_package_version_changes_in_cargo_files(self):
        self.assertEqual(self.run_cut('1.2.5')[0], 0)
        self.assertEqual(self.get('app/Cargo.toml'),
                         self.FILES['app/Cargo.toml'].replace('version = "1.2.4"', 'version = "1.2.5"', 1))
        self.assertEqual(tomllib.loads(self.get('app/Cargo.lock'))['package'],
                         [{'name': 'aaa', 'version': '1.2.4'},
                          {'name': 'localsky', 'version': '1.2.5', 'dependencies': ['aaa']},
                          {'name': 'localsky-model', 'version': '1.2.5'}])

    def test_the_program_has_one_version(self):
        manifest = repository_file('app/Cargo.toml')
        version = cut.current_version(manifest)
        # The Dockerfile and the workflows take the first line of its kind.
        self.assertEqual(re.search(r'^version = "(.*)"$', manifest, re.M).group(1), version)
        locked = {p['name']: p['version'] for p in tomllib.loads(repository_file('app/Cargo.lock'))['package']}
        for name in cut.crates(manifest):
            path = 'app/Cargo.toml' if name == 'localsky' else f'app/crates/{name}/Cargo.toml'
            package = tomllib.loads(repository_file(path))['package']
            self.assertEqual((package['name'], package['version']), (name, {'workspace': True}))
            self.assertEqual(locked[name], version)
        self.assertEqual({p.parent.name for p in tools.ROOT.glob('app/crates/*/Cargo.toml')} | {'localsky'},
                         set(cut.crates(manifest)))

    def test_changelog_section_gets_the_version_and_the_date(self):
        text = cut.cut_changelog(self.FILES['CHANGELOG.md'], '1.2.5', '2026-12-26')
        self.assertIn('## [Unreleased]\n\n## [1.2.5] - 2026-12-26\n\n### Fixed\n\n- A thing.\n\n## [1.2.4]', text)
        # The release takes its notes from this section.
        with patch.dict(os.environ, {'GITHUB_REF': 'refs/tags/v1.2.5', 'GITHUB_SHA': 'a' * 40}), \
             patch.object(release.subprocess, 'check_output', return_value='a' * 40):
            self.run_cut('1.2.5')
            self.assertEqual(release.validate(self.root), ('v1.2.5', '### Fixed\n\n- A thing.'))

    def test_a_long_release_text_is_refused(self):
        text = '## [Unreleased]\n\n- ' + 'word ' * cut.RELEASE_WORDS + '\n\n## [1.2.4] - 2026-12-25\n'
        with self.assertRaisesRegex(ValueError, 'at most'):
            cut.cut_changelog(text, '1.2.5', '2026-12-26')

    def test_every_release_text_is_short(self):
        for section in re.split(r'^(?=## \[)', repository_file('CHANGELOG.md'), flags=re.M)[1:]:
            heading, body = section.split('\n', 1)
            self.assertLessEqual(len(body.split()), cut.RELEASE_WORDS, heading)

    def test_readmes_and_api_reference_name_the_new_version(self):
        self.run_cut('1.3.0')
        self.assertIn('LocalSky **1.3.0** uses response contract **2.10.0**', self.get('docs/src/api.md'))
        self.assertIn('**New in 1.3**', self.get('README.public.md'))
        self.assertIn('ghcr.io/silenthooligan/localsky:1.3.0', self.get('README.md'))
        self.assertIn('## 1.2.4 public release', self.get('README.md'))  # history stays

    def test_the_badge_of_the_readmes_names_the_version(self):
        self.run_cut('1.2.5')
        self.assertIn('aria-label="release: v1.2.5"', self.get(cut.BADGE))
        self.assertEqual(repository_file(cut.BADGE),
                         cut.release_badge(cut.current_version(repository_file('app/Cargo.toml'))))
        self.assertEqual(repository_file('docs/assets/badges/license.svg'),
                         cut.badge('license', 'Apache 2.0', '#0f766e'))
        # The private tree has the public readme beside its own.
        readme = 'README.public.md' if (tools.ROOT / 'README.public.md').exists() else 'README.md'
        self.assertIn(f'src="{cut.BADGE}"', repository_file(readme))
        self.assertNotIn('shields.io', repository_file(readme))

    def test_exports_are_the_ones_the_check_accepts(self):
        self.run_cut('1.2.5')
        self.assertIn('Pin localsky:1.2.5.', self.get('docs/src/llms-full.txt'))
        self.assertIn('service 1.2.5, API 2.10.0', self.get('docs/src/llms.txt'))
        done = subprocess.run([sys.executable, '-X', 'utf8', '.github/scripts/build-doc-assets.py', '--check'],
                              cwd=self.root, capture_output=True, text=True)
        self.assertEqual(done.returncode, 0, done.stderr)

    def test_check_names_the_changes_and_writes_nothing(self):
        before = self.snapshot()
        code, said = self.run_cut('1.2.5', '--check')
        self.assertEqual(code, 0)
        self.assertEqual(self.snapshot(), before)
        for name in ('app/Cargo.toml', 'app/Cargo.lock', 'CHANGELOG.md', 'docs/src/api.md', 'README.md', 'docs/src/llms.txt'):
            self.assertIn(f'  {name}\n', said)
        self.assertNotIn('  README.public.md\n', said)  # still 1.2

    def test_what_is_left_by_hand_is_listed(self):
        said = self.run_cut('1.3.0')[1]
        for part in ('localsky-ha', 'localsky-apps', 'The tag v1.3.0', 'deploy/prod/docker-compose.yml', 'digest',
                     'the heading says 1.3 now', 'README.md:3 still names 1.2.4'):
            self.assertIn(part, said)

    def test_a_cut_that_cannot_be_right_changes_nothing(self):
        before = self.snapshot()
        for version in ('1.2.4', '1.1.9', '1.3', 'v1.2.5'):
            code, said = self.run_cut(version)
            self.assertEqual(code, 1, version)
            self.assertIn('Nothing was changed.', said)
        self.assertEqual(self.snapshot(), before)
        self.put('CHANGELOG.md', '# Changelog\n\n## [Unreleased]\n\n## [1.2.4] - 2026-12-25\n\n- Before.\n')
        before = self.snapshot()
        self.assertIn('nothing stands under [Unreleased]', self.run_cut('1.2.5')[1])
        self.assertEqual(self.snapshot(), before)

    def test_line_ends_of_a_windows_checkout_stay(self):
        (self.root / 'CHANGELOG.md').write_bytes(self.FILES['CHANGELOG.md'].replace('\n', '\r\n').encode())
        self.run_cut('1.2.5')
        data = (self.root / 'CHANGELOG.md').read_bytes()
        self.assertEqual(data.count(b'\n'), data.count(b'\r\n'))
        self.assertIn(b'## [1.2.5]', data)

    def test_the_real_files_can_be_cut(self):
        major, minor, patch_number = cut.current_version(repository_file('app/Cargo.toml')).split('.')
        unreleased = repository_file('CHANGELOG.md').split('## [Unreleased]')
        if len(unreleased) < 2 or not unreleased[1].split('\n## [')[0].strip():
            self.skipTest('nothing is unreleased')
        old, files = cut.plan(tools.ROOT, f'{major}.{minor}.{int(patch_number) + 1}', '2026-12-26')
        self.assertLessEqual({'app/Cargo.toml', 'app/Cargo.lock', 'CHANGELOG.md', 'docs/src/api.md', 'docs/src/llms.txt',
                              'docs/src/llms-full.txt'}, set(files))


class SignedOrigin(unittest.TestCase):
    """The contents list is made with the image; the signature comes after the release."""

    def setUp(self):
        self.release = repository_file('.github/workflows/release.yml')
        self.before, self.attest = self.release.split('\n  attest:\n')

    def test_nothing_waits_for_the_signature(self):
        self.assertIn('needs: [images, publish]', self.attest)
        self.assertNotIn('attest', ''.join(line for line in self.before.splitlines() if 'needs' in line))
        self.assertNotRegex(self.attest, r'(?m)^  \S')  # the last job, so nothing after it needs it
        self.assertNotIn('continue-on-error', self.attest)

    def test_the_job_may_sign_and_nothing_else(self):
        allowed = self.attest.split('permissions:\n')[1].split('    steps:')[0]
        self.assertEqual(sorted(allowed.split()), ['attestations:', 'id-token:', 'write', 'write'])
        for name in ('release.yml', 'docker.yml'):
            text = repository_file(f'.github/workflows/{name}').replace(self.attest, '')
            self.assertNotIn('id-token', text)
            self.assertNotIn('attestations:', text)

    def test_every_action_of_the_job_is_pinned_by_commit(self):
        used = re.findall(r'uses: (\S+)', self.attest)
        self.assertTrue(any(action.startswith('actions/attest@') for action in used))
        for action in used:
            self.assertRegex(action, r'@[0-9a-f]{40}$')

    def test_it_signs_the_digest_the_promotion_recorded(self):
        self.assertIn('name: release-images', self.attest)
        self.assertIn('jq -er .digest release-images.json', self.attest)
        self.assertIn('subject-digest: ${{ steps.image.outputs.digest }}', self.attest)
        self.assertIn("'digest': digest", repository_file('.github/scripts/release.py'))
        self.assertIn('name: release-images', repository_file('.github/workflows/docker.yml'))

    def test_only_a_published_image_gets_a_contents_list(self):
        # A local load refuses both, and a rehearsal would fail on them.
        build = stage(repository_file('.github/workflows/docker.yml'), 'id: build\n', '- name: Native startup')
        self.assertIn("sbom: ${{ inputs.publish && 'true' || '' }}", build)
        self.assertIn("provenance: ${{ inputs.publish && 'mode=max' || '' }}", build)
        self.assertIn('load: ${{ !inputs.publish }}', build)


class Publication(unittest.TestCase):
    def test_older_retry_cannot_downgrade_latest(self):
        self.assertEqual(release.promotion_tags('v0.9.2', 'v0.9.3'), ['0.9.2'])
        self.assertEqual(release.promotion_tags('v0.9.10', 'v0.9.9'), ['0.9.10', '0.9', 'latest'])
        self.assertEqual(release.promotion_tags('v0.9.3', None), ['0.9.3', '0.9', 'latest'])

    def test_preview_and_beta_policy(self):
        self.assertEqual(release.promotion_tags('v1.0.0-rc.1', 'v0.9.2'), ['1.0.0-rc.1'])
        self.assertEqual(release.promotion_tags('v1.0.0-alpha', None), ['1.0.0-alpha'])
        self.assertEqual(release.promotion_tags('v1.0.0-beta.1', 'v0.9.2'), ['1.0.0-beta.1', '1.0', 'latest'])
        self.assertEqual(release.promotion_tags('v1.0.0-beta.1', 'v1.0.0'), ['1.0.0-beta.1'])

    def test_invalid_tag(self):
        for tag in ['main', 'vnext', 'v0.9.2;echo secret']:
            with self.assertRaises(ValueError):
                release.version_key(tag)

    def test_api_outage_is_not_mistaken_for_missing_release(self):
        failed = subprocess.CompletedProcess([], 1, '', 'gh: Bad Gateway (HTTP 502)')
        with patch.object(release.subprocess, 'run', return_value=failed) as run, patch.object(release.time, 'sleep'):
            with self.assertRaisesRegex(RuntimeError, 'HTTP 502'):
                release.api('repos/test/app/releases/latest', missing_ok=True)
            self.assertEqual(run.call_count, 3)

    def test_api_retry_recovers_without_skipping_check(self):
        failed = subprocess.CompletedProcess([], 1, '', 'gh: Bad Gateway (HTTP 502)')
        passed = subprocess.CompletedProcess([], 0, '{"tag_name":"v0.9.2"}', '')
        with patch.object(release.subprocess, 'run', side_effect=[failed, passed]), patch.object(release.time, 'sleep'):
            self.assertEqual(release.api('repos/test/app/releases/latest'), {'tag_name': 'v0.9.2'})

    def test_404_is_the_only_absence(self):
        missing = subprocess.CompletedProcess([], 1, '', 'gh: Not Found (HTTP 404)')
        with patch.object(release.subprocess, 'run', return_value=missing):
            self.assertIsNone(release.api('repos/test/app/releases/latest', missing_ok=True))
            with self.assertRaises(RuntimeError):
                release.api('repos/test/app/releases/latest')

    def test_already_published_retry_does_not_mutate_release(self):
        existing = {'draft': False, 'prerelease': False, 'html_url': 'https://github.com/test/app/releases/tag/v0.9.2'}
        with patch.dict(os.environ, {'GITHUB_REPOSITORY': 'test/app'}), \
             patch.object(release, 'validate', return_value=('v0.9.2', 'notes')), \
             patch.object(release, 'api', return_value=existing), patch.object(release.subprocess, 'run') as run:
            release.publish()
            run.assert_not_called()

    def test_partial_rerun_after_manual_recovery_does_not_retag_images(self):
        existing = {'draft': False, 'prerelease': False, 'html_url': 'https://github.com/test/app/releases/tag/v0.9.2'}
        with patch.dict(os.environ, {'GITHUB_REPOSITORY': 'test/app', 'GITHUB_SHA': 'a' * 40}), \
             patch.object(release, 'validate', return_value=('v0.9.2', 'notes')), \
             patch.object(release, 'api', return_value=existing), \
             patch.object(release.Path, 'write_text') as write, patch.object(release.subprocess, 'run') as run:
            release.promote(Path('absent-digests'))
            run.assert_not_called()
            self.assertTrue(json.loads(write.call_args.args[0])['already_published'])

    def test_incomplete_mirror_credentials_fail_before_any_registry_write(self):
        with patch.dict(os.environ, {'GITHUB_REPOSITORY': 'test/app', 'DOCKERHUB_TOKEN': 'test', 'DOCKERHUB_USERNAME': ''}), \
             patch.object(release, 'validate', return_value=('v0.9.2', 'notes')), \
             patch.object(release, 'api', return_value=None), patch.object(release.subprocess, 'run') as run:
            with self.assertRaisesRegex(ValueError, 'no DOCKERHUB_USERNAME'):
                release.promote(Path('absent-digests'))
            run.assert_not_called()

    def test_draft_is_not_silently_accepted_as_published(self):
        with patch.dict(os.environ, {'GITHUB_REPOSITORY': 'test/app'}), \
             patch.object(release, 'validate', return_value=('v0.9.2', 'notes')), \
             patch.object(release, 'api', return_value={'draft': True, 'prerelease': False}):
            with self.assertRaisesRegex(ValueError, 'draft/prerelease'):
                release.publish()

    def test_both_architectures_must_match_release_sha(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            sha = 'a' * 40
            for arch in ('amd64', 'arm64'):
                (root / f'{arch}.json').write_text(json.dumps({'source': sha, 'architecture': arch, 'digest': 'sha256:' + 'b' * 64}))
            self.assertEqual(len(release.image_refs(root, 'test/app', sha)), 2)
            (root / 'arm64.json').write_text(json.dumps({'source': 'wrong revision', 'architecture': 'arm64', 'digest': 'sha256:' + 'b' * 64}))
            with self.assertRaisesRegex(ValueError, 'Image proof does not match'):
                release.image_refs(root, 'test/app', sha)
            (root / 'arm64.json').unlink()
            with self.assertRaises(FileNotFoundError):
                release.image_refs(root, 'test/app', sha)

    def test_validate_rejects_branch_version_drift_and_wrong_sha(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / 'app').mkdir(exist_ok=True)
            (root / 'app/Cargo.toml').write_text('[workspace.package]\nversion = "0.9.3"\n')
            (root / 'CHANGELOG.md').write_text('## [0.9.3]\nA fix.\n')
            with patch.dict(os.environ, {'GITHUB_REF': 'refs/heads/main'}):
                with self.assertRaisesRegex(ValueError, 'requires a version tag'):
                    release.validate(root)
            with patch.dict(os.environ, {'GITHUB_REF': 'refs/tags/v0.9.2'}):
                with self.assertRaisesRegex(ValueError, 'differs from app/Cargo.toml'):
                    release.validate(root)
            with patch.dict(os.environ, {'GITHUB_REF': 'refs/tags/v0.9.3', 'GITHUB_SHA': 'a' * 40}), \
                 patch.object(release.subprocess, 'check_output', side_effect=['a' * 40, 'b' * 40]):
                with self.assertRaisesRegex(ValueError, 'source mismatch'):
                    release.validate(root)

    def test_branch_rehearsal_validates_source_without_using_existing_version_tag(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / 'app').mkdir(exist_ok=True)
            (root / 'app/Cargo.toml').write_text('[workspace.package]\nversion = "0.9.2"\n')
            (root / 'CHANGELOG.md').write_text('## [0.9.2]\nThe existing release notes.\n')
            with patch.dict(os.environ, {'GITHUB_REF': 'refs/heads/ci-fix', 'GITHUB_SHA': 'a' * 40}), \
                 patch.object(release.subprocess, 'check_output', return_value='a' * 40) as git:
                self.assertEqual(release.validate(root, verify_only=True), ('v0.9.2', 'The existing release notes.'))
                git.assert_called_once_with(['git', 'rev-parse', 'HEAD'], text=True)

    def test_missing_release_notes_fail_validation(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / 'app').mkdir(exist_ok=True)
            (root / 'app/Cargo.toml').write_text('[workspace.package]\nversion = "0.9.3"\n')
            (root / 'CHANGELOG.md').write_text('## [0.9.2]\nOnly old notes.\n')
            with patch.dict(os.environ, {'GITHUB_REF': 'refs/tags/v0.9.3', 'GITHUB_SHA': 'a' * 40}), \
                 patch.object(release.subprocess, 'check_output', return_value='a' * 40):
                with self.assertRaisesRegex(ValueError, 'Missing CHANGELOG'):
                    release.validate(root)

    def test_first_publication_uses_tag_and_notes_but_old_version_never_sets_latest(self):
        for tag, latest, flag in [('v0.9.3', 'v0.9.2', '--latest'),
                                  ('v0.9.2', 'v0.9.3', '--latest=false')]:
            with self.subTest(tag=tag), \
                 patch.dict(os.environ, {'GITHUB_REPOSITORY': 'test/app', 'GITHUB_RUN_ID': '42'}), \
                 patch.object(release, 'validate', return_value=(tag, 'Specific release notes.')), \
                 patch.object(release, 'api', side_effect=[None, {'tag_name': latest}]), \
                 patch.object(release.Path, 'write_text') as write, patch.object(release.subprocess, 'run') as run:
                release.publish()
                command = run.call_args.args[0]
                self.assertIn(flag, command)
                self.assertIn('--verify-tag', command)
                self.assertIn('--notes-file', command)
                changes = ' · [Code changes](https://github.com/test/app/compare/v0.9.2...v0.9.3)'
                self.assertEqual(write.call_args.args[0],
                                 'Specific release notes.\n\n[How to update](https://localsky.io/docs/upgrading)'
                                 + (changes if flag == '--latest' else '') + '\n')
                self.assertIn('Specific release notes.', write.call_args.args[0])


if __name__ == '__main__':
    unittest.main()
