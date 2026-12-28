"""Run the repo's actual data-only generators without linking the Metal backend."""
from pathlib import Path
import re, subprocess, shutil, os
root=Path.cwd()
assert (root/'engine/crates').is_dir()
src=root/'engine/crates/carto-session/src'
dst=root/'engine/target/portable-schema'
dst.mkdir(exist_ok=True, parents=True)
shutil.copytree(src/'capabilities', dst/'capabilities', dirs_exist_ok=True)
mod=dst/'capabilities/mod.rs'
s=mod.read_text()
s=s[:s.index('mod adapters;')]+s[s.index('mod art;'):]
s=s.replace('pub mod registry;', '')
mod.write_text(s[:s.index('pub fn schema_file_contents()')].rstrip().rsplit('}',1)[0]+'}\n')
def constant(file,n):
    return re.search('pub const '+n+r':.*?;(?:\n|$)',(src/(file+'.rs')).read_text(),re.S).group()
code='mod capabilities;\nmod policy {'+constant('policy','PROTECTION_ROWS')+'}\nmod terrain_execution {'+constant('terrain_execution','AGENT_BENCHMARK_MAX_SIZE')+'}\nmod host_context {pub struct ContextSection;impl ContextSection {'+constant('host_context','NAMES')+'}}\n'
code+='''fn main(){
    capabilities::validate().unwrap();
    std::fs::write("schemas/capabilities.json",capabilities::to_file_contents()).unwrap();
    std::fs::write("schemas/catalog.schema.json",carto_catalog::schema_file_contents()).unwrap();
}
'''
(dst/'main.rs').write_text(code)
dst.joinpath('Cargo.toml').write_text('''[package]
name="portable-schema"
version="0.1.0"
edition="2024"
[workspace]
[[bin]]
name="portable-schema"
path="main.rs"
[dependencies]
carto-catalog={path="../../crates/carto-catalog"}
serde={version="1",features=["derive"]}
serde_json={version="1",features=["preserve_order","float_roundtrip"]}
schemars={version="1.2",features=["uuid1","preserve_order"]}
''')
shutil.copyfile(root/'engine/Cargo.lock',dst/'Cargo.lock')
subprocess.run(['cargo','run','--quiet','--manifest-path',dst/'Cargo.toml'],env=dict(os.environ,CARGO_TARGET_DIR=str(root/'engine/target'),RUSTFLAGS='-A dead_code'),check=True)
