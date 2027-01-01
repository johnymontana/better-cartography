// Standalone Studio design study. Load terrain-data.js first, including over file://.
// drawTerrain(canvas, { heading, tilt, height, width, x, y }, { labels, water,
// relief, solid, fast }) draws synchronously and returns { hidden, outside, pixelsPerKm }.
// Heading looks clockwise from grid north, tilt is degrees below horizontal,
// height is exaggeration above 1,900 m, width is km, x/y pan the target east/north
// in km. At 42 km, the full crop fits inside the canvas with margins. The view
// may letterbox on diagonals or narrow canvases. Use pixelsPerKm when panning.
// Set CSS dimensions. Use fast during a drag, redraw on release.
// This is an orthographic heightfield illustration, not a production renderer.
// Visibility checks sampled sightlines to five chosen points. They say nothing
// about the visible area of a lake or about observer visibility outside this crop.
(() => {
    'use strict';
    const W = 512, H = 768, cellsPerKm = 20, pivot = 1900;
    const z = new Float32Array(W * H);
    const water = new Uint8Array(z.length);
    const { heights, water: mask } = window.tetonsGrid;
    const bytes = atob(heights), runs = atob(mask);
    for (let i = 0, j = 0, altitude = 0; i < z.length; i++) {
        const code = bytes.charCodeAt(j++);
        altitude = code === 255 ? bytes.charCodeAt(j++) * 256 + bytes.charCodeAt(j++)
            : altitude + code - 127;
        z[i] = (altitude - pivot) / 50;
    }
    for (let i = 0, j = 0; i < runs.length; i += 3) {
        const count = runs.charCodeAt(i + 1) * 256 + runs.charCodeAt(i + 2);
        water.fill(runs.charCodeAt(i), j, j + count);
        j += count;
    }

    // Precompute color independently of the exaggerated geometry. A broad light
    // pass gives the range its structure. Shorter passes bring back small ridges.
    const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));
    const ramp = [
        [1900, 219, 208, 166], [2100, 201, 206, 156], [2360, 142, 177, 136],
        [2640, 117, 154, 131], [2880, 161, 171, 141], [3140, 193, 182, 153],
        [3390, 203, 194, 179], [3800, 237, 236, 228], [4160, 248, 247, 243]
    ];
    const light = new Float32Array(z.length);
    function lighting(radius, weight) {
        const side = (radius * 2) ** 2;
        for (let y = radius; y < H - radius; y++) {
            for (let x = radius; x < W - radius; x++) {
                const p = y * W + x;
                const u = z[p + radius] - z[p - radius];
                const v = z[p + W * radius] - z[p - W * radius];
                const lit = (0.72*u + 0.47*v + 1.02*radius) / Math.sqrt(side + u*u + v*v);
                const hollow = (4*z[p] - z[p+radius] - z[p-radius] - z[p+radius*W] - z[p-radius*W]) / radius;
                light[p] += weight * (lit - 0.51 + 0.087*hollow);
            }
        }
    }
    lighting(1, 0.43);
    lighting(3, 0.32);
    lighting(9, 0.25);
    // Approximate ridge shadows using a fixed north-west grid light.
    const shadow = new Float32Array(z.length);
    for (let y = 1; y < H; y++) {
        for (let x = 1; x < W; x++) {
            const p = y*W+x;
            shadow[p] = Math.max(0, z[p-W-1] + shadow[p-W-1] - z[p] - 0.74);
        }
    }
    const colors = new Map();
    function paint(relief, hydro, solid) {
        const key = solid ? 4 : Number(relief) + 2*Number(hydro);
        if (colors.has(key)) return colors.get(key);
        const palette = new Uint8ClampedArray(z.length * 3);
        const plaster = [238,229,208], shadowTint = [0.86,0.73,0.61];
        const sunlight = [116,111,97], blue = [28,137,151];
        colors.set(key, palette);
        for (let p = 0; p < z.length; p++) {
            const h = z[p] * 50 + pivot;
            let band = 1;
            while (band < ramp.length - 1 && h > ramp[band][0]) band++;
            const a = ramp[band - 1], b = ramp[band], f = (h - a[0]) / (b[0] - a[0]);
            const tone = (relief || solid) ? light[p] - 0.17*Math.min(1,shadow[p]/5) : 0;
            const shade = clamp(tone,-0.94,0), sun = Math.max(0, tone);
            const lake = hydro && !solid ? water[p] % 5 / 4 : 0;
            const river = hydro && !solid ? Math.floor(water[p] / 5) : 0;
            const coverage = Math.max(lake, Math.min(0.89, river * 0.43));
            const grain = (Math.imul(p ^ (p >>> 5), 2654435761) >> 23) / 51;
            const edge = p > W && p < water.length - W
                ? Math.min(1, lake) * (16-water[p-1]%5-water[p+1]%5-water[p-W]%5-water[p+W]%5) : 0;
            for (let c = 0; c < 3; c++) {
                const base = solid ? plaster[c] : a[c+1] + f*(b[c+1] - a[c+1]);
                const lit = base * (1 + shadowTint[c] * shade) +
                    sun * (solid ? 47 : sunlight[c]) + grain;
                const tint = blue[c] + (1 - lake) * 27 + 2.7*edge + grain;
                palette[3*p+c] = lit + coverage * (tint - lit);
            }
        }
        return palette;
    }

    // Rendering and anchor checks use the same bilinear elevation field.
    function sample(x, y) {
        const i = clamp(x | 0, 0, W - 2), j = clamp(y | 0, 0, H - 2);
        const k = j * W + i, u = x - i, v = y - j;
        return (1-v)*((1-u)*z[k] + u*z[k+1]) + v*((1-u)*z[k+W] + u*z[k+W+1]);
    }
    // Grid coordinates in 50 m cells, centered on samples. Each lake
    // anchor is a point inside the NHD polygon. The summit marks the DEM maximum.
    const anchors = [
        ['Jackson Lake', 464, 138], ['Leigh Lake', 371, 284],
        ['Jenny Lake', 386, 394], ['Phelps Lake', 280, 661],
        ['Grand Teton', 269, 445]
    ];
    function visible(x, y, sin, cos, slope) {
        const h = sample(x,y);
        for (let t = 0.5; ; t += 0.5) {
            const i = x - t*sin, j = y + t*cos;
            if (i < 0 || j < 0 || i > W-1 || j > H-1) return true;
            if (sample(i,j) > h + slope*t + 0.03) return false;
        }
    }

    // At a fixed screen x the orthographic sightline is a vertical section of
    // the DEM. Traverse it from near to far, scan-converting only the segments
    // above the current silhouette. This also resolves occlusion during orbit.
    function raster(image, cam, palette, solid, fast) {
        const { sin, cos, pitch, lift, scale, tx, ty, cx, cy, base } = cam;
        const { width, height, data } = image;
        const step = fast ? 2 : 0.65;
        for (let col = 0; col < width; col++) {
            const r = (col + 0.5 - cx) / scale;
            const x0 = tx + r*cos, y0 = ty + r*sin;
            const u = -x0/sin, v = (W-1-x0)/sin, a = y0/cos, b = (y0-H+1)/cos;
            const near = Math.max(Math.min(u,v), Math.min(a,b));
            const far = Math.min(Math.max(u,v), Math.max(a,b));
            if (near >= far) continue;
            let prev = cy - (near*pitch + sample(x0+near*sin,y0-near*cos)*lift) * scale;
            let top = Math.min(height, Math.round(prev));
            const ground = Math.min(height, Math.round(cy - (near*pitch - base)*scale));
            const face = Math.min(u,v) > Math.min(a,b) ? 0.85 : 0.98;
            for (let row = Math.max(0, top); row < ground; row++) {
                const index = (row*width+col)*4;
                const tint = face * (0.89 + 0.095 * (ground-row) / (ground-top));
                data[index] = (solid ? 227 : 185) * tint;
                data[index+1] = (solid ? 212 : 169) * tint;
                data[index+2] = (solid ? 186 : 144) * tint;
                data[index+3] = 255;
            }
            for (let t = near; t < far && top > 0;) {
                const next = Math.min(t + step, far);
                const y = cy - (next*pitch + sample(x0+next*sin,y0-next*cos)*lift) * scale;
                const row0 = Math.max(0, Math.round(y));
                if (row0 < top) {
                    const factor = (next-t) / (prev-y);
                    for (let row = row0; row < top; row++) {
                        const d = next - (row + 0.5 - y) * factor;
                        const xx = x0 + d*sin, yy = y0 - d*cos;
                        const i = Math.min(W - 2, xx | 0), j = Math.min(H - 2, yy | 0);
                        const k = 3 * (j*W+i), m = k + 3*W;
                        const dx = xx - i, dy = yy - j;
                        const index = (row*width+col)*4;
                        for (let c = 0; c < 3; c++) {
                            data[index+c] = (1-dy)*((1-dx)*palette[k+c]+dx*palette[k+3+c])
                                + dy*((1-dx)*palette[m+c]+dx*palette[m+3+c]);
                        }
                        data[index+3] = 255;
                    }
                    top = row0;
                }
                t = next;
                prev = y;
            }
        }
    }

    function letter(ctx, points, width, height) {
        const size = clamp(width / 62, 11, 16);
        const taken = [];
        ctx.lineJoin = ctx.lineCap = 'round';
        ctx.textBaseline = 'middle';
        ctx.textAlign = 'center';
        for (const { name, x, y, summit } of points) {
            ctx.font = (summit ? 'bold ' : 'italic ') + size + 'px Georgia, "Times New Roman", serif';
            const w = ctx.measureText(name).width + 10;
            const direction = summit || name === 'Jackson Lake' ? -1 : 1;
            let px, py;
            for (const [side, offset] of [[0,1],[1,1],[-1,1],[0,2],[0,-1],[1,-1],[-1,-1]]) {
                px = clamp(x + side*w*0.65, w/2+4, width-w/2-4);
                py = clamp(y + direction*offset*size*2.65, size, height-size);
                const overlapsPoint = points.some(p => Math.abs(p.x-px) < w/2+3 && Math.abs(p.y-py) < size);
                const overlapsLabel = taken.some(([a,b,c]) => Math.abs(px-a) < (w+c)/2 && Math.abs(py-b) < size*1.6);
                if (!overlapsPoint && !overlapsLabel) break;
            }
            taken.push([px,py,w]);
            const ink = summit ? '#302a20' : '#0c4653';
            const paper = '#fffcf0';
            ctx.beginPath();
            ctx.moveTo(x,y);
            ctx.lineTo(px,py - Math.sign(py-y)*size*0.72);
            ctx.strokeStyle = paper;
            ctx.lineWidth = 2;
            ctx.stroke();
            ctx.strokeStyle = ink;
            ctx.lineWidth = 0.85;
            ctx.stroke();
            ctx.beginPath();
            ctx.arc(x,y,2.7,0,Math.PI*2);
            ctx.fillStyle = ink;
            ctx.fill();
            ctx.strokeStyle = paper;
            ctx.lineWidth = 1.15;
            ctx.stroke();
            ctx.lineWidth = 3.8;
            ctx.strokeText(name,px,py);
            ctx.fillText(name,px,py);
        }
    }

    const buffers = new WeakMap();
    window.drawTerrain = (canvas, camera = {}, opts = {}) => {
        const width = canvas.clientWidth || canvas.width;
        const height = canvas.clientHeight || canvas.height;
        const { heading = 270, tilt = 25, height: factor = 2, width: km = 42, x = 0, y = 0 } = camera;
        const { labels = true, water: hydro = true, relief = true, solid = false, fast = false } = opts;
        const theta = Number.isFinite(heading) ? heading * (Math.PI / 180) : 0;
        const alpha = clamp(tilt,10,90) * Math.PI / 180;
        const sin = Math.sin(theta) || 1e-12, cos = Math.cos(theta) || 1e-12;
        const pitch = Math.sin(alpha), lift = Math.cos(alpha) * factor;
        const tx = (W-1)/2+x*cellsPerKm, ty = (H-1)/2-y*cellsPerKm;
        const base = (solid ? 19 : 10) * Math.cos(alpha);
        // Fit the unpanned crop first. The terrain envelope changes continuously
        // with heading, tilt and height. A smaller width intentionally zooms in.
        const span = Math.abs(cos)*(W-1) + Math.abs(sin)*(H-1);
        const bottom = -base - (Math.abs(sin)*(W-1) + Math.abs(cos)*(H-1))*pitch/2;
        let top = -Infinity;
        for (let j = 0; j < H; j++) {
            const start = ((1-W)*sin/2 - (j-(H-1)/2)*cos)*pitch;
            for (let i = 0; i < W; i++) {
                top = Math.max(top, start + i*sin*pitch + z[j*W+i]*lift);
            }
        }
        const scale = Math.min(width/(42*cellsPerKm), 0.92*width/span, 0.84*height/(top-bottom)) *
            42 / Math.max(1,km);
        const cx = width/2, cy = height/2 + scale*(top+bottom)/2;
        function project(i,j,h) {
            const u = i-tx, v = j-ty;
            return [cx+(u*cos+v*sin)*scale, cy-((u*sin-v*cos)*pitch + h)*scale];
        }
        const hidden = [], outside = [], points = [];
        for (const [name,i,j] of anchors) {
            const summit = name === 'Grand Teton';
            const [px,py] = project(i,j,z[j*W+i]*lift);
            if (!visible(i,j,sin,cos,pitch/lift)) {
                if (!summit) hidden.push(name);
            } else if (px<0 || py<0 || px>=width || py>=height) {
                if (!summit) outside.push(name);
            } else if (summit ? !opts.lakesOnly : hydro) {
                points.push({name, x:px, y:py, summit});
            }
        }
        if (!width || !height) return { hidden, outside, pixelsPerKm:scale*cellsPerKm };
        const dpr = Math.min(window.devicePixelRatio || 1, 2, 2600/width, 2000/height);
        const size = fast ? Math.min(dpr, 840/width, 850/height) : Math.min(Math.max(dpr,1.5),2100/width,2100/height);
        const w = Math.max(1,Math.round(width*size)), h = Math.max(1,Math.round(height*size));
        if (canvas.clientWidth && canvas.clientHeight) {
            if (canvas.width !== Math.round(width*dpr)) canvas.width = Math.round(width*dpr);
            if (canvas.height !== Math.round(height*dpr)) canvas.height = Math.round(height*dpr);
        }
        const ctx = canvas.getContext('2d');
        ctx.setTransform(canvas.width/width,0,0,canvas.height/height,0,0);
        ctx.clearRect(0,0,width,height);
        const palette = paint(relief,hydro,solid);
        let buffer = buffers.get(canvas);
        if (!buffer || buffer.image.width !== w || buffer.image.height !== h) {
            const layer = document.createElement('canvas');
            layer.width = w;
            layer.height = h;
            const source = layer.getContext('2d');
            buffer = { layer, source, image: source.createImageData(w,h) };
            buffers.set(canvas,buffer);
        } else {
            buffer.image.data.fill(0);
        }
        const { layer, source, image } = buffer;
        raster(image, {sin,cos,pitch,lift,tx,ty,base,scale:scale*size,cx:cx*size,cy:cy*size}, palette, solid, fast);
        source.putImageData(image,0,0);
        ctx.save();
        ctx.beginPath();
        for (const [i,j] of [[0,0],[W-1,0],[W-1,H-1],[0,H-1]]) ctx.lineTo(...project(i,j,-base));
        ctx.closePath();
        ctx.shadowBlur = fast ? 0 : 16*dpr;
        ctx.shadowOffsetY = 7*dpr;
        ctx.shadowColor = 'rgba(48,53,38,0.19)';
        ctx.fillStyle = '#b8a98c';
        ctx.fill();
        ctx.restore();
        ctx.imageSmoothingQuality = 'high';
        ctx.drawImage(layer,0,0,width,height);
        if (labels && !solid) letter(ctx,points,width,height);
        return { hidden, outside, pixelsPerKm:scale*cellsPerKm };
    };
})();
