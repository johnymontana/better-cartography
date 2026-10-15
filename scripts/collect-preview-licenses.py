#!/usr/bin/env python3
"""Collect bounded upstream notices for the internal preview; never build or install.

Normal carto-ffi dependency edges and all pinned Swift packages form a conservative
inventory, not a claim that every listed package survives linker dead stripping.
"""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys
import tarfile
import urllib.parse
import urllib.request

ROOT = Path(__file__).resolve().parent.parent
MAX_FILE = 2 * 1024 * 1024
MAX_TREE = 16 * 1024 * 1024
MAX_FILES = 100000
EXTRA_NOTICES = {'FTL.TXT', 'GPLv2.TXT', 'README.ijg', 'LICENSE.ijg', 'PATENTS', 'AUTHORS'}
NOTICE = re.compile(r"^(?:licen[sc]e|notices?|copying|copyright|unlicense|third[-_ ]party[-_ ](?:licenses?|notices?))(?:[._ -]|$)", re.I)
SKIP = {'.git', '.build', 'target', 'build', 'node_modules', '.swiftpm'}


def output(*args):
    return subprocess.check_output([str(x) for x in args], text=True).strip()


def digest(data):
    return hashlib.sha256(data).hexdigest()


def safe_relative(name):
    path = PurePosixPath(name)
    if path.is_absolute() or '..' in path.parts or not path.parts:
        raise ValueError(f'Unsafe notice path: {name}')
    return path


def is_notice(path):
    return path.name in EXTRA_NOTICES or bool(NOTICE.match(path.name)) or any(p.lower() in {'licenses', 'licences'} for p in path.parts[:-1])


def notice_files(root):
    """Stay inside one declared source root; never follow links or hidden trees."""
    visited = 0
    for parent, dirs, files in os.walk(root, followlinks=False):
        dirs[:] = sorted(d for d in dirs if d not in SKIP and not d.startswith('.')
                         and not (Path(parent) / d).is_symlink())
        for name in sorted(files):
            visited += 1
            if visited > MAX_FILES:
                raise ValueError(f'Notice scan exceeded {MAX_FILES} files in {root.name}')
            path = Path(parent) / name
            relative = path.relative_to(root)
            if path.is_symlink() or name.startswith('.') or not is_notice(relative):
                continue
            if path.stat().st_size > MAX_FILE:
                raise ValueError(f'Notice exceeds size limit: {relative}')
            yield relative.as_posix(), path.read_bytes()


def skia_notice_repository(repository):
    """Map only explicit GitHub mirrors; keep other pinned Google sources intact."""
    match = re.fullmatch(r'https://(?:chromium|skia)\.googlesource\.com(/[A-Za-z0-9_./-]+)', repository)
    if not match:
        raise ValueError('Unexpected Skia dependency repository')
    path = match[1].removesuffix('/')
    parts = path.split('/')[1:]
    if any(part in {'', '.', '..'} for part in parts):
        raise ValueError('Unsafe Skia dependency repository path')
    if parts[:2] == ['external', 'github.com']:
        if len(parts) != 4:
            raise ValueError('Ambiguous Skia GitHub mirror path')
        owner, repo = parts[2], parts[3].removesuffix('.git')
        if (not re.fullmatch(r'[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?', owner)
                or not re.fullmatch(r'[A-Za-z0-9_.-]+', repo) or repo in {'.', '..'}):
            raise ValueError('Unsafe Skia GitHub repository path')
        return f'https://github.com/{owner}/{repo}'
    return repository.removesuffix('/')


class Collector:
    def __init__(self, args):
        self.args = args
        self.entries = []
        self.missing = []
        self.gaps = []
        self.trees = {}

    def save(self, component, relative, data, origin):
        relative = safe_relative(relative)
        target = self.args.output / component / relative
        # Reject symlinked destinations even when packaging into an existing directory.
        for parent in (target, *target.parents):
            if parent == self.args.output.parent:
                break
            if parent.is_symlink():
                raise ValueError(f'Symlink destination is not permitted: {target}')
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(data)
        return {'file': target.relative_to(self.args.output).as_posix(),
                'sha256': digest(data), 'bytes': len(data), 'origin': origin}

    def get(self, url, limit):
        key = hashlib.sha256(url.encode()).hexdigest()
        cached = self.args.cache / key
        checksum = self.args.cache / (key + '.sha256')
        if cached.is_file() and checksum.is_file():
            data = cached.read_bytes()
            if len(data) <= limit and digest(data) == checksum.read_text().strip():
                return data
            raise ValueError('License source cache checksum mismatch')
        if not self.args.fetch:
            raise ValueError(f'Uncached pinned upstream notice: {url}')
        request = urllib.request.Request(url, headers={'User-Agent': 'Better-Cartography-preview-notices'})
        with urllib.request.urlopen(request, timeout=20) as response:
            data = response.read(limit + 1)
        if len(data) > limit:
            raise ValueError(f'Upstream notice response exceeds {limit} bytes')
        self.args.cache.mkdir(parents=True, exist_ok=True)
        cached.write_bytes(data)
        checksum.write_text(digest(data) + '\n')
        return data

    def upstream(self, repository, revision, component):
        url = urllib.parse.urlparse(repository or '')
        parts = url.path.removesuffix('.git').strip('/').split('/')
        if url.scheme != 'https' or url.hostname != 'github.com' or len(parts) != 2 or not re.fullmatch('[a-fA-F0-9]{40}', revision or ''):
            raise ValueError('Missing supported GitHub repository and immutable source revision')
        owner, repo = parts
        key = (owner, repo, revision)
        if key not in self.trees:
            tree_url = f'https://api.github.com/repos/{owner}/{repo}/git/trees/{revision}?recursive=1'
            tree = json.loads(self.get(tree_url, MAX_TREE))
            if tree.get('truncated'):
                raise ValueError(f'Incomplete upstream tree for {owner}/{repo}')
            self.trees[key] = tree['tree']
        files = []
        for item in self.trees[key]:
            path = safe_relative(item['path'])
            if item['type'] != 'blob' or not is_notice(path) or any(x.startswith('.') for x in path.parts):
                continue
            if item.get('size', MAX_FILE + 1) > MAX_FILE:
                raise ValueError(f'Upstream notice too large: {owner}/{repo}/{path}')
            if len(files) >= 300:
                raise ValueError(f'Too many upstream notices in {owner}/{repo}')
            raw = f'https://raw.githubusercontent.com/{owner}/{repo}/{revision}/{urllib.parse.quote(path.as_posix())}'
            data = self.get(raw, MAX_FILE)
            git_hash = hashlib.sha1(b'blob ' + str(len(data)).encode() + b'\0' + data).hexdigest()
            if git_hash != item['sha']:
                raise ValueError(f'Pinned Git blob mismatch: {owner}/{repo}/{path}')
            files.append(self.save(component, 'upstream/' + path.as_posix(), data, raw))
        if not any(len(PurePosixPath(f['file']).parts) == len(PurePosixPath(component).parts) + 2 for f in files):
            raise ValueError(f'No upstream root notice in {owner}/{repo}@{revision}')
        return files

    def cargo(self):
        metadata = json.loads(output('cargo', 'metadata', '--manifest-path', ROOT / 'engine/Cargo.toml',
                                     '--format-version', '1', '--locked', '--offline',
                                     '--filter-platform', 'aarch64-apple-darwin'))
        packages = {p['id']: p for p in metadata['packages']}
        nodes = {n['id']: n for n in metadata['resolve']['nodes']}
        todo = [p['id'] for p in packages.values() if p['name'] == 'carto-ffi']
        seen = set()
        while todo:
            key = todo.pop()
            if key in seen:
                continue
            seen.add(key)
            todo.extend(d['pkg'] for d in nodes[key]['deps'] if any(k['kind'] is None for k in d['dep_kinds']))
        for key in sorted(seen):
            package = packages[key]
            root = Path(package['manifest_path']).parent
            component = f"cargo/{package['name']}-{package['version']}"
            entry = dict(ecosystem='cargo', name=package['name'], version=package['version'],
                         license_expression=package['license'], repository=package['repository'],
                         source=package['source'] or 'workspace', files=[])
            for relative, data in notice_files(root):
                entry['files'].append(self.save(component, relative, data, 'package/' + relative))
            has_root = any('/' not in f['file'].removeprefix(component + '/') for f in entry['files'])
            if package['name'].startswith('carto-'):
                entry['files'] += [self.save(component, p, (ROOT / p).read_bytes(), 'workspace/' + p) for p in ('LICENSE', 'NOTICE')]
                has_root = True
            if not has_root and root.parent.joinpath('.git').exists():
                for relative, data in notice_files(root.parent):
                    if '/' not in relative:
                        entry['files'].append(self.save(component, 'workspace-' + relative, data, 'git-workspace/' + relative))
                        has_root = True
            if not has_root and package['name'] == 'pdqselect' and package['version'] == '0.1.0':
                # This historical crate omitted license files/VCS metadata and its
                # declared repository no longer exists. Preserve its own author and
                # dual-license declaration plus the standard Apache alternative.
                entry['files'] += [self.save(component, 'Cargo.toml.orig', (root / 'Cargo.toml.orig').read_bytes(), 'published-crate/Cargo.toml.orig'),
                                   self.save(component, 'LICENSE-APACHE-2.0', (ROOT / 'LICENSE').read_bytes(), 'workspace/LICENSE (standard Apache-2.0 text)')]
                entry['notice_provenance'] = 'Published crate declares Apache-2.0/MIT; standalone upstream notice was omitted. Standard Apache-2.0 alternative supplied with original attribution metadata.'
                has_root = True
            if not has_root:
                try:
                    vcs = json.loads((root / '.cargo_vcs_info.json').read_text())
                    revision = vcs['git']['sha1']
                    entry['upstream_revision'] = revision
                    entry['files'] += self.upstream(package['repository'], revision, component)
                except (ValueError, OSError, KeyError) as error:
                    self.missing.append(f"{component}: {str(error).replace(str(Path.home()), '<local-home>').replace(str(ROOT), '<source-root>')}")
            self.entries.append(entry)
            if package['name'] == 'libduckdb-sys':
                if package['version'] != '1.10506.0':
                    raise ValueError('Update pinned DuckDB notice sources for changed libduckdb-sys')
                archive = root / 'duckdb.tar.gz'
                copied = []
                with tarfile.open(archive, 'r:gz') as source:
                    for member in source:
                        path = safe_relative(member.name)
                        if member.isfile() and is_notice(path):
                            if member.size > MAX_FILE:
                                raise ValueError('DuckDB embedded notice exceeds size limit')
                            copied.append(self.save('embedded/duckdb', path.as_posix(), source.extractfile(member).read(), 'libduckdb-sys/duckdb.tar.gz/' + path.as_posix()))
                self.entries.append(dict(ecosystem='embedded', name='duckdb-source-archive',
                                         version=package['version'], archive_sha256=digest(archive.read_bytes()), files=copied))
                if not copied:
                    self.gaps.append('The published libduckdb-sys source archive omits standalone notices; the pinned upstream DuckDB source inventory below supplies them.')
        skia = sorted(self.args.target_dir.glob('release/build/skia-bindings-*/out/skia/LICENSE_SKIA'))
        unique = {}
        for path in skia:
            unique[digest(path.read_bytes())] = path
        if not unique:
            self.missing.append('Skia build output LICENSE_SKIA is missing')
        for sha, path in unique.items():
            files = [self.save('embedded/skia', sha[:12] + '-LICENSE_SKIA', path.read_bytes(), 'release/build/skia-bindings/out/skia/LICENSE_SKIA')]
            self.entries.append(dict(ecosystem='embedded', name='skia-binary', files=files))
        self.skia_deps()
        self.duckdb_notices()

    def googlesource_notices(self, repository, revision, component):
        if not re.fullmatch('[a-f0-9]{40}', revision):
            raise ValueError('Unexpected Skia dependency repository or revision')
        repository = skia_notice_repository(repository)
        if repository.startswith('https://github.com/'):
            return self.upstream(repository, revision, component)
        pending = [('', 0)]
        files = []
        while pending:
            path, depth = pending.pop()
            url = f'{repository}/+/{revision}/{path}?format=JSON'
            raw = self.get(url, MAX_TREE)
            tree = json.loads(raw.split(b'\n', 1)[1])
            for item in tree['entries']:
                name = item['name']
                relative = safe_relative(path + name)
                if item['type'] == 'tree' and depth < 2 and name.lower() in {'doc', 'docs', 'source', 'licenses', 'licences'}:
                    pending.append((relative.as_posix() + '/', depth + 1))
                elif item['type'] == 'blob' and is_notice(relative):
                    file_url = f'{repository}/+/{revision}/{relative.as_posix()}?format=TEXT'
                    data = base64.b64decode(self.get(file_url, MAX_FILE * 2), validate=False)
                    if len(data) > MAX_FILE:
                        raise ValueError('Skia dependency notice exceeds limit')
                    git_hash = hashlib.sha1(b'blob ' + str(len(data)).encode() + b'\0' + data).hexdigest()
                    if git_hash != item['id']:
                        raise ValueError(f'Pinned Skia notice mismatch: {component}/{relative}')
                    files.append(self.save(component, relative.as_posix(), data, file_url))
        if not files:
            raise ValueError(f'No notices for pinned Skia dependency {component}')
        return files

    def skia_deps(self):
        import tomllib
        manifest = tomllib.loads((ROOT / 'vendor/skia-bindings/Cargo.toml').read_text())
        if manifest['package']['metadata']['skia'] != 'm153-0.101.2':
            raise ValueError('Update pinned Skia notice source for changed skia-bindings')
        revision = '61e7ca4e99062cdd0ab69445d5963fb3365778f6'
        component = 'embedded/skia-source'
        files = self.upstream('https://github.com/rust-skia/skia', revision, component)
        url = f'https://raw.githubusercontent.com/rust-skia/skia/{revision}/DEPS'
        deps = self.get(url, MAX_FILE)
        files.append(self.save(component, 'DEPS', deps, url))
        self.entries.append(dict(ecosystem='embedded', name='skia-source', version='m153-0.101.2', revision=revision, files=files))
        # Parse only literal pinned externals, never execute the upstream DEPS file.
        pattern = r'^\s*"third_party/externals/([^"/]+)"\s*:\s*"(https://[^"@]+)@([a-f0-9]{40})"'
        for match in re.finditer(pattern, deps.decode(), re.M):
            name, repo, commit = match.groups()
            component = 'embedded/skia-deps/' + name
            files = self.googlesource_notices(repo, commit, component)
            self.entries.append(dict(ecosystem='embedded', name='skia-deps-' + name, repository=repo, revision=commit, files=files))

    def duckdb_notices(self):
        sources = [
            ('duckdb', '069cc9f9b5be802405797faecc284961b07c70ef', '1.5.6'),
            ('duckdb-spatial', '04270fe7bb4eb412765cce8afde0276a9d81d3ba', '04270fe'),
        ]
        for name, revision, version in sources:
            component = 'embedded/' + name + '-upstream'
            repo = 'https://github.com/duckdb/' + name
            files = self.upstream(repo, revision, component)
            manifests = ['.github/config/extensions/spatial.cmake'] if name == 'duckdb' else ['vcpkg.json', 'CMakeLists.txt']
            for path in manifests:
                url = f'https://raw.githubusercontent.com/duckdb/{name}/{revision}/{path}'
                files.append(self.save(component, path, self.get(url, MAX_FILE), url))
            self.entries.append(dict(ecosystem='embedded', name=name, version=version, repository=repo, revision=revision, files=files))
        manifest = ROOT / 'deps/preview/spatial-notices.json'
        if not manifest.is_file():
            self.missing.append('Pinned spatial native dependency notice manifest is missing')
            return
        supplement = json.loads(manifest.read_text())
        self.save('embedded/spatial-native', 'source-manifest.json', manifest.read_bytes(), 'deps/preview/spatial-notices.json')
        for original in supplement['components']:
            name = original['name']
            if not re.fullmatch('[A-Za-z0-9_.-]+', name):
                raise ValueError('Unsafe spatial component name')
            files = []
            for notice in original['files']:
                url = notice['url']
                parsed = urllib.parse.urlparse(url)
                if parsed.scheme != 'https' or parsed.username or parsed.password:
                    raise ValueError('Spatial notices must use public HTTPS source URLs')
                if not re.fullmatch('[a-f0-9]{64}', notice['sha256']):
                    raise ValueError('Spatial notice requires a SHA-256 pin')
                data = self.get(url, MAX_FILE)
                if digest(data) != notice['sha256']:
                    raise ValueError(f'Spatial notice checksum mismatch: {name}')
                files.append(self.save('embedded/spatial-native/' + name, notice['path'], data, url))
            if not files:
                self.missing.append('Spatial component has no notices: ' + name)
            entry = {k: v for k, v in original.items() if k != 'files'}
            entry.update(ecosystem='spatial-native', files=files)
            self.entries.append(entry)

    def model_notices(self):
        """The offline model bundle's LICENSE/NOTICE per catalog entry (#503), from the
        committed copies under deps/preview/model-notices, each checked against its pin."""
        pins_path = ROOT / 'deps/preview/model-notices.json'
        catalog_path = ROOT / 'app/Packages/CartoAgent/Sources/CartoAgent/Catalog/Resources/model-catalog.json'
        if not pins_path.is_file():
            self.missing.append('Pinned model notice manifest is missing')
            return
        pins = json.loads(pins_path.read_text())
        catalog = json.loads(catalog_path.read_text())
        for entry in catalog['entries']:
            name = entry['id']
            if not re.fullmatch('[A-Za-z0-9_.-]+', name):
                raise ValueError('Unsafe model entry id')
            if name not in pins:
                self.missing.append(f'Model notices are not pinned: {name}')
                continue
            files = []
            for notice in ('LICENSE', 'NOTICE'):
                path = ROOT / 'deps/preview/model-notices' / name / notice
                if not path.is_file() or path.is_symlink():
                    self.missing.append(f'Model notice missing: {name}/{notice}')
                    continue
                data = path.read_bytes()
                if digest(data) != pins[name][notice]['sha256']:
                    raise ValueError(f'Model notice checksum mismatch: {name}/{notice}')
                origin = pins[name][notice].get('source', path.relative_to(ROOT).as_posix())
                files.append(self.save('models/' + name, notice, data, origin))
            reference = entry['reference']
            self.entries.append(dict(ecosystem='model', name=name, repository='https://huggingface.co/' + reference['repo'],
                                     revision=reference['revision'], license_expression=entry['licence']['spdx'],
                                     scope='notices of the offline model bundle (scripts/package-preview.py --model-bundle); the app itself carries no weights',
                                     files=files))

    def swift(self):
        resolved = ROOT / 'app/BetterCartography.xcodeproj/project.xcworkspace/xcshareddata/swiftpm/Package.resolved'
        pins = json.loads(resolved.read_text())['pins']
        checkouts = {p.name.lower(): p for p in (self.args.source_packages / 'checkouts').iterdir() if p.is_dir() and not p.is_symlink()}
        for pin in pins:
            identity = pin['identity']
            root = checkouts.get(identity.lower())
            if root is None:
                self.missing.append(f'Swift checkout missing: {identity}')
                continue
            revision = output('git', '-C', root, 'rev-parse', 'HEAD')
            if revision != pin['state']['revision']:
                raise ValueError(f'Swift checkout differs from Package.resolved: {identity}')
            component = f'swift/{identity}'
            entry = dict(ecosystem='swift', name=identity, version=pin['state'].get('version'),
                         revision=revision, repository=pin['location'], license_expression=None, files=[])
            for relative, data in notice_files(root):
                entry['files'].append(self.save(component, relative, data, 'checkout/' + relative))
            if not any('/' not in f['file'].removeprefix(component + '/') for f in entry['files']):
                self.missing.append(f'Swift root license/notice missing: {identity}')
            self.entries.append(entry)

    def collect(self):
        self.args.output.mkdir(parents=True, exist_ok=True)
        for name, path in [('Engine-LICENSE', ROOT / 'LICENSE'), ('Engine-NOTICE', ROOT / 'NOTICE'), ('Application-LICENSE', ROOT / 'app/LICENSE')]:
            if not path.is_file() or path.is_symlink():
                raise ValueError(f'Required root notice missing: {name}')
            self.save('project', name + '.txt', path.read_bytes(), path.relative_to(ROOT).as_posix())
        self.cargo()
        self.swift()
        self.model_notices()
        inventory = dict(schema_version=1, scope='carto-ffi normal dependency closure plus every pinned Swift checkout; build/dev dependency edges excluded; conservative package inventory, not linker membership',
                         cargo_lock_sha256=digest((ROOT / 'engine/Cargo.lock').read_bytes()),
                         entries=self.entries, material_missing_notices=self.missing, inventory_limits=self.gaps)
        (self.args.output / 'dependency-notices.json').write_text(json.dumps(inventory, indent=2, sort_keys=True) + '\n')
        print(json.dumps(dict(components=len(self.entries), copied_files=sum(len(e['files']) for e in self.entries), missing=self.missing, limits=self.gaps), indent=2))
        if self.missing:
            raise ValueError(f'{len(self.missing)} components have missing material notices; inventory written, package must not publish')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True, help='Destination notice directory; preserves unrelated native notices')
    parser.add_argument('--cache', type=Path, default=ROOT / 'deps/downloads/preview/license-sources')
    parser.add_argument('--fetch', action='store_true', help='Allow bounded downloads of notices at pinned upstream revisions')
    parser.add_argument('--source-packages', type=Path, default=ROOT / 'app/build/SourcePackages')
    parser.add_argument('--target-dir', type=Path, default=ROOT / 'engine/target')
    args = parser.parse_args()
    try:
        Collector(args).collect()
    except (ValueError, OSError, subprocess.CalledProcessError, KeyError) as error:
        parser.exit(1, f'Notice collection failed: {error}\n')


if __name__ == '__main__':
    main()
