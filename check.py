from pathlib import Path
import re
def change(path, old, new):
    p=Path('crates/'+path)
    code=p.read_text()
    assert old in code
    p.write_text(code.replace(old,new))
change('carto-data/Cargo.toml','features = ["bundled", "json", "parquet"]','features = []')
Path('crates/carto-data/build.rs').write_text('fn main() {}')
change('carto-render/Cargo.toml','["metal", "ganesh", "textlayout"]','["textlayout"]')
change('carto-render/Cargo.toml','["dep:objc2", "dep:objc2-metal"]','[]')
change('carto-render/Cargo.toml','objc2 = { version = "0.6", optional = true }','')
change('carto-render/Cargo.toml','objc2-metal = { version = "0.3", optional = true }','')
base=Path('crates/carto-render/src/metal.rs')
src=base.read_text()
off=base.with_suffix('')/'offscreen.rs'
def methods(code):
    return re.sub(r'pub fn other_queue.*\n','', ''.join(m+' unimplemented!() }\n' for m in re.findall(r'pub (?:unsafe )?fn [^{]+\{',code)))
code="""#![allow(unused_variables)]
use std::ffi::c_void;
use carto_core::display_list::DisplayList;
use carto_core::style::Color;
use crate::RenderError;
use crate::picture::PictureKeys;
use crate::scene::ViewTransform;
pub struct TerrainSubmissionStats {pub used_bytes:u64, pub peak_bytes:u64, pub limit_bytes:u64}
pub struct MetalRenderer;
"""+src[src.index('pub type Handle'):src.index('/// A Skia GPU context')]+methods(src[:src.index('pub type Handle')])+'impl MetalRenderer {\n'+methods(src[src.index('impl MetalRenderer {'):src.index('unsafe fn draw_into(')])+'}\n'+ methods(src[src.index('pub unsafe fn with_shared_renderer<R>'):]) +"""
pub mod offscreen {
use super::*;
pub struct CompletionFence;
pub struct Texture;
pub struct Offscreen;
impl CompletionFence {pub fn wait(&mut self)->Result<(),RenderError>{unimplemented!()}}
impl Offscreen {
"""+methods(off.read_text().split('impl Offscreen {',1)[1])+"}}"
base.write_text(code)
change('carto-render/src/raster.rs','canvas.recording_context().is_none()','true')
