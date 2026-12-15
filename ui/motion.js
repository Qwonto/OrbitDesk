/*
 * ORBIT · Quicksilver
 * One continuous casting, three interlocking folds. The material and the mesh
 * are generated here. No images, network requests or external rendering engine.
 */
(() => {
  'use strict';
  let canvas = document.getElementById('motion-canvas');
  if (!canvas) return;

  const { min, max, sin, cos, sqrt, PI, exp } = Math;
  const tau = 2 * PI;
  const clamp = x => min(1, max(0, x));
  const mapSize = 320;

  // Paint a small photographic studio in normal space. The reflection vector
  // (x, y, z) hits sloping flags, two long windows and a ceiling softbox.
  // Stereographic projection reserves extra resolution for grazing reflections.
  function studio() {
    const map = new Uint8ClampedArray(mapSize * mapSize * 4);
    function ramp(a, b, x) {
      const t = clamp((x - a) / (b - a));
      return t * t * (3 - 2 * t);
    }
    function strip(distance, width) {
      const u = 1 + distance * distance / (width * width * 8);
      const h = u * u, k = h * h;
      return 1 / (k * k);
    }
    for (let j = 0, k = 0; j < mapSize; j++) {
      const v = (2 * j + 1) / mapSize - 1;
      for (let i = 0; i < mapSize; i++, k += 4) {
        const u = (2 * i + 1) / mapSize - 1;
        const s = 2 / (1 + u * u + v * v);
        const nz = max(0, s - 1);
        const x = 2 * s * u * nz, y = 2 * s * v * nz, z = 2 * nz * nz - 1;
        const horizon = y - .20 * x + .14 * z;
        const key = x + .39 * y - .06 * z;
        const back = y + .20 * x + .45 * z;
        let l = .45 + .21 * y + .14 * x + .15 * z;
        l += .25 * ramp(.25, .68, horizon) - .49 * strip(horizon - .025, .24);
        l += .35 * strip(horizon - .21, .06) * ramp(.62, -.54, x);
        l += .40 * strip(horizon + .43, .19) + .13 * strip(horizon + .47, .038);
        l -= .26 * strip(horizon + .68, .15);
        l += .24 * strip(back + .80, .13);
        l += .61 * strip(key + .82, .10) + .26 * strip(key + .67, .21);
        l -= .39 * strip(key - .80, .17) * ramp(-.8, .4, z);
        l += .45 * strip(key - .67, .08) * ramp(-.4, .4, z);
        l -= .47 * strip(back - .62, .14) * ramp(-.8, .83, x);
        l += .21 * strip(back - .73, .064);
        l -= .28 * strip(y - .88 + .08 * x, .077) * ramp(.3, -.25, z);
        l += .13 * strip(y - .94 + .04 * x, .056) + .42 * strip(nz, .10);
        l = .03 + .97 / (1 + exp(5.5 * (.46 - l)));
        // Soften the high angular frequencies at the silhouette, especially on small displays.
        const rim = .48 + .16 * v - .05 * u;
        l = rim + (l - rim) * ramp(.10, .45, nz);
        const warmth = .13 * strip(horizon + .44, .22) * ramp(.4, -.9, x);
        const cool = .09 * strip(l - .53, .31) + .009;
        map[k] = 255 * (l - .59 * cool + warmth);
        map[k + 1] = 255 * (l + .31 * warmth);
        map[k + 2] = 255 * (l + .88 * cool - .34 * warmth);
        map[k + 3] = 255;
      }
    }
    return new Uint8Array(map.buffer);
  }

  // Closed sweep with a slightly asymmetric oval cross-section. The positions,
  // normals and ambient visibility live in one reusable, interleaved buffer.
  function casting(rings, edges) {
    const vertices = new Float32Array(rings * edges * 7);
    const indices = new Uint16Array(rings * edges * 6);
    const spine = new Float32Array(rings * 3);
    const sideX = new Float32Array(edges), sideY = new Float32Array(edges);
    for (let j = 0; j < edges; j++) {
      const v = tau * j / edges;
      const ripple = 1 + .026 * cos(3 * v) + .014 * sin(3 * v);
      sideX[j] = cos(v) * ripple;
      sideY[j] = sin(v) * ripple;
    }
    for (let i = 0, k = 0; i < rings; i++) {
      const row = i * edges, next = ((i + 1) % rings) * edges;
      for (let j = 0; j < edges; j++) {
        const j1 = (j + 1) % edges;
        indices[k++] = row + j;  indices[k++] = next + j; indices[k++] = row + j1;
        indices[k++] = row + j1; indices[k++] = next + j; indices[k++] = next + j1;
      }
    }

    function shape(t, energy, aspect) {
      const v = vertices;
      const pitch = .30 + .16 * sin(t * .71);
      const yaw = .13 + .20 * sin(t * .92);
      const roll = .18 + .10 * sin(t * .83);
      const a = cos(pitch), b = sin(pitch), c = cos(yaw), d = sin(yaw);
      const e = cos(roll), f = sin(roll);
      const fold = .04 + .40 * sin(t * .54);
      for (let i = 0; i < rings; i++) {
        const u = tau * i / rings;
        const x = .71 * (sin(u) + 1.85 * sin(2 * u)) + .068 * sin(3 * u + t);
        const y = .42 * (cos(u) - 1.85 * cos(2 * u)) + .057 * cos(3 * u + .57 * t);
        const z = -.59 * sin(3 * u + fold) + .05 * cos(2 * u - .8 * t);
        const Y = a * y - b * z, Z = b * y + a * z, X = c * x + d * Z;
        spine[3 * i]     = e * X - f * Y;
        spine[3 * i + 1] = f * X + e * Y;
        spine[3 * i + 2] = c * Z - d * x;
      }

      // Keep the frame of the sweep attached to the sculpture, not the camera.
      const gx = e * d * a + f * b, gy = f * d * a - e * b, gz = c * a;
      const turn = 1.30 + .53 * sin(.80 * t) + .21 * energy;
      let left = 10, right = -10, bottom = 10, top = -10;
      for (let i = 0, k = 0; i < rings; i++) {
        const u = tau * i / rings;
        const q = 3 * i, q0 = 3 * ((i + rings - 1) % rings), q1 = 3 * ((i + 1) % rings);
        const dx = spine[q1] - spine[q0], dy = spine[q1 + 1] - spine[q0 + 1];
        const dz = spine[q1 + 2] - spine[q0 + 2];
        const n = 1 / sqrt(dx * dx + dy * dy + dz * dz);
        const tx = dx * n, ty = dy * n, tz = dz * n;
        const sx = ty * gz - tz * gy, sy = tz * gx - tx * gz, sz = tx * gy - ty * gx;
        const l = 1 / sqrt(sx * sx + sy * sy + sz * sz);
        const ux = sx * l, uy = sy * l, uz = sz * l;
        const vx = uy * tz - uz * ty, vy = uz * tx - ux * tz, vz = ux * ty - uy * tx;
        const twist = turn + u + .49 * cos(2 * u - .89 * t);
        const width = .396 + .069 * cos(2 * u - t) + .043 * sin(3 * u + t) - .014 * cos(5 * u + .7 * t);
        const depth = .174 + .042 * sin(2 * u + t * .89);
        const cu = cos(twist), su = sin(twist);
        for (let j = 0; j < edges; j++, k += 7) {
          const ca = sideX[j] * width, sa = sideY[j] * depth;
          const m = cu * ca - su * sa, o = su * ca + cu * sa;
          const X = spine[q] + m * ux + o * vx;
          const Y = spine[q + 1] + m * uy + o * vy;
          const Z = spine[q + 2] + m * uz + o * vz;
          const lens = 1 / (1 - .085 * Z);
          const x = v[k] = X * lens, y = v[k + 1] = Y * lens;
          v[k + 2] = Z;
          left = min(left, x); right = max(right, x);
          bottom = min(bottom, y); top = max(top, y);
        }
      }

      // Differentiate the deformed surface across both seams. Sample the other
      // folds of the casting for a soft contact shadow at the crossings.
      const stride = 7 * edges, light = .029 * sin(t * .94);
      for (let i = 0, k = 0; i < rings; i++) {
        const prev = i === 0 ? v.length - stride : -stride;
        const next = i === rings - 1 ? stride - v.length : stride;
        for (let j = 0; j < edges; j++, k += 7) {
          const p = k + prev, q = k + next;
          const r = j === 0 ? k + stride - 7 : k - 7;
          const s = j === edges - 1 ? k - stride + 7 : k + 7;
          const ax = v[q] - v[p], ay = v[q + 1] - v[p + 1], az = v[q + 2] - v[p + 2];
          const bx = v[s] - v[r], by = v[s + 1] - v[r + 1], bz = v[s + 2] - v[r + 2];
          const X = ay * bz - az * by, Y = az * bx - ax * bz, Z = ax * by - ay * bx;
          const inv = 1 / sqrt(X * X + Y * Y + Z * Z);
          const nx = X * inv, ny = Y * inv, nz = Z * inv;
          let shade = 0;
          for (let z = 0; z < spine.length; z += spine.length / 16) {
            const px = spine[z] - v[k], py = spine[z + 1] - v[k + 1], pz = spine[z + 2] - v[k + 2];
            const d2 = .02 + px * px + py * py + pz * pz;
            shade += max(0, nx * px + ny * py + nz * pz) / (d2 * sqrt(d2));
          }
          v[k + 3] = nx + (.075 * v[k] + light) * nz;
          v[k + 4] = ny + .115 * v[k + 1] * nz;
          v[k + 5] = nz;
          v[k + 6] = (.94 + .14 * v[k + 2]) / (1 + shade * .20);
        }
      }
      // Fit the true silhouette rather than stretching the shape to the stage.
      const cx = (right + left) * .5, cy = (top + bottom) * .5;
      const scale = min(1.91 * aspect / (right - left), 1.79 / (top - bottom));
      const lift = .037 + .018 * sin(t * .7);
      for (let k = 0; k < v.length; k += 7) {
        v[k] = (v[k] - cx) * scale / aspect;
        v[k + 1] = (v[k + 1] - cy) * scale + lift;
      }
    }
    return { vertices, indices, shape };
  }

  function webgl(gl, mesh, map) {
    const program = gl.createProgram();
    function attach(type, source) {
      const shader = gl.createShader(type);
      gl.shaderSource(shader, source);
      gl.compileShader(shader);
      gl.attachShader(program, shader);
      gl.deleteShader(shader);
    }
    attach(gl.VERTEX_SHADER, `
      attribute vec3 position;
      attribute vec4 surface;
      varying mediump vec4 metal;
      void main() {
        metal = surface;
        gl_Position = vec4(position.xy, -.36 * position.z, 1.);
      }
    `);
    attach(gl.FRAGMENT_SHADER, `
      precision mediump float;
      uniform sampler2D studio;
      uniform vec3 tint;
      varying mediump vec4 metal;
      void main() {
        vec3 n = normalize(metal.xyz);
        vec2 uv = .5 + .5 * n.xy / (1. + max(0., n.z));
        vec3 silver = texture2D(studio, uv).rgb;
        gl_FragColor = vec4(silver * metal.w * tint, 1.);
      }
    `);
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return null;
    gl.useProgram(program);
    const tint = gl.getUniformLocation(program, 'tint');
    gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, mapSize, mapSize, 0, gl.RGBA, gl.UNSIGNED_BYTE, map);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, mesh.indices, gl.STATIC_DRAW);
    gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ARRAY_BUFFER, mesh.vertices.byteLength, gl.DYNAMIC_DRAW);
    for (const [name, size, offset] of [['position', 3, 0], ['surface', 4, 12]]) {
      const loc = gl.getAttribLocation(program, name);
      gl.enableVertexAttribArray(loc);
      gl.vertexAttribPointer(loc, size, gl.FLOAT, false, 28, offset);
    }
    gl.enable(gl.DEPTH_TEST);
    gl.enable(gl.CULL_FACE);
    if (gl.getError() !== gl.NO_ERROR) return null;
    return color => {
      gl.viewport(0, 0, canvas.width, canvas.height);
      gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, mesh.vertices);
      gl.uniform3fv(tint, color);
      gl.drawElements(gl.TRIANGLES, mesh.indices.length, gl.UNSIGNED_SHORT, 0);
    };
  }

  // Edge can have hardware acceleration disabled by policy. Rasterize the same
  // casting into Canvas 2D at a lower triangle count and bounded pixel budget.
  function software(ctx, mesh, map) {
    const v = mesh.vertices, indices = mesh.indices;
    let image, depth;
    return color => {
      const { width, height } = canvas;
      if (!image || image.width !== width || image.height !== height) {
        image = ctx.createImageData(width, height);
        depth = new Float32Array(width * height);
      }
      const rgba = image.data;
      rgba.fill(0); depth.fill(-10);
      for (let i = 0; i < v.length; i += 7) {
        v[i] = (1 + v[i]) * width * .5 - .5;
        v[i + 1] = (1 - v[i + 1]) * height * .5 - .5;
      }
      for (let i = 0; i < indices.length; i += 3) {
        const a = indices[i] * 7, b = indices[i + 1] * 7, c = indices[i + 2] * 7;
        const x = v[a], y = v[a + 1];
        const bx = v[b] - x, by = v[b + 1] - y, cx = v[c] - x, cy = v[c + 1] - y;
        const den = bx * cy - cx * by;
        if (den >= -.00001) continue;
        const x0 = max(0, Math.ceil(x + min(0, bx, cx))), x1 = min(width - 1, Math.floor(x + max(0, bx, cx)));
        const y0 = max(0, Math.ceil(y + min(0, by, cy))), y1 = min(height - 1, Math.floor(y + max(0, by, cy)));
        for (let j = y0; j <= y1; j++) {
          for (let k = x0, p = j * width + x0; k <= x1; k++, p++) {
            const w = ((k - x) * cy - (j - y) * cx) / den;
            const h = ((j - y) * bx - (k - x) * by) / den;
            const f = 1 - w - h;
            if (w < 0 || h < 0 || f < 0) continue;
            const z = f * v[a + 2] + w * v[b + 2] + h * v[c + 2];
            if (z <= depth[p]) continue;
            depth[p] = z;
            const nx = f * v[a + 3] + w * v[b + 3] + h * v[c + 3];
            const ny = f * v[a + 4] + w * v[b + 4] + h * v[c + 4];
            const nz = f * v[a + 5] + w * v[b + 5] + h * v[c + 5];
            const m = .5 * mapSize / (sqrt(nx * nx + ny * ny + nz * nz) + max(0, nz));
            const u = min(mapSize - 1.001, max(0, .5 * mapSize + nx * m - .5));
            const t = min(mapSize - 1.001, max(0, .5 * mapSize + ny * m - .5));
            const u0 = Math.floor(u), t0 = Math.floor(t);
            const left = (u0 + t0 * mapSize) * 4, below = left + mapSize * 4;
            const du = u - u0, dt = t - t0;
            const ao = f * v[a + 6] + w * v[b + 6] + h * v[c + 6];
            for (let ch = 0; ch < 3; ch++) {
              const lo = map[left + ch] * (1 - du) + map[left + ch + 4] * du;
              const hi = map[below + ch] * (1 - du) + map[below + ch + 4] * du;
              rgba[p * 4 + ch] = (lo + (hi - lo) * dt) * ao * color[ch];
            }
            rgba[p * 4 + 3] = 255;
          }
        }
      }
      ctx.putImageData(image, 0, 0);
    };
  }

  const reduced = matchMedia('(prefers-reduced-motion: reduce)');
  const working = new Set(['queued', 'planning', 'running', 'summarizing', 'synthesizing']);
  const settled = {
    stopping: [1, .87, .70],
    offline: [.63, .67, .72],
    cancelled: [.76, .79, .82],
    failed: [.91, .73, .70]
  };
  const neutral = [1, 1, 1];
  let visible = true, enabled = true, gpu = false, width = 0, height = 0;
  let previous = 0, frame = 0, time = 0, energy = 0, target = 0;
  let color = neutral, status = 'idle', budget = 30;
  let mesh, paint, material;
  const onscreen = () => visible && !document.hidden && width > 0 && height > 0;
  let modal = !!document.querySelector('dialog[open]');
  const moving = () => enabled && !modal && !reduced.matches && color === neutral;
  window.addEventListener('orbit:modal', ({ detail }) => {
    modal = !!detail?.open;
    refresh();
  });

  function tick(now) {
    frame = 0;
    if (!onscreen() || !paint) return;
    const animate = moving();
    const elapsed = now - previous;
    const fps = min(budget, gpu ? (target ? 45 : 30) : 22);
    if (!animate || !previous || elapsed + 1 >= 1000 / fps) {
      const start = performance.now();
      const dt = animate && previous ? min(.10, elapsed * .001) : 0;
      previous = now;
      energy += (target - energy) * (1 - exp(-dt * 2.8));
      time += dt * ((status === 'completed' ? .13 : .26) + .43 * energy);
      mesh.shape(time, energy, width / height);
      paint(color);
      const cost = performance.now() - start;
      budget = min(45, max(12, budget + (cost > 16 ? -2 : .15)));
    }
    if (animate) frame = requestAnimationFrame(tick);
  }
  function refresh() {
    if (frame) cancelAnimationFrame(frame);
    previous = 0;
    frame = onscreen() && paint ? requestAnimationFrame(tick) : 0;
  }

  function resize() {
    const w = canvas.clientWidth, h = canvas.clientHeight;
    const limit = gpu ? 760000 : 255000;
    const dpr = min(2, max(gpu ? 1.45 : 1.6, window.devicePixelRatio || 1), sqrt(limit / max(1, w * h)));
    const px = max(1, Math.round(w * dpr)), py = max(1, Math.round(h * dpr));
    if (width === w && height === h && canvas.width === px && canvas.height === py) return;
    width = w; height = h;
    canvas.width = px; canvas.height = py;
    const shadow = min(.32 * w, .54 * h);
    canvas.style.backgroundImage = 'radial-gradient(ellipse ' + shadow +
      'px 4.8% at 51% 95%, rgba(3,8,15,.31), rgba(3,8,15,.12) 48%, transparent 100%)';
    refresh();
  }

  const sizeObserver = 'ResizeObserver' in window ? new ResizeObserver(resize) : null;
  const visibility = 'IntersectionObserver' in window ? new IntersectionObserver(([entry]) => {
    if (entry.target === canvas && visible !== entry.isIntersecting) {
      visible = entry.isIntersecting;
      refresh();
    }
  }) : null;
  function observe() {
    sizeObserver?.observe(canvas);
    visibility?.observe(canvas);
    resize();
  }

  function useCanvas(replace) {
    // A canvas that has already acquired WebGL cannot also acquire a 2D context.
    if (replace) {
      sizeObserver?.disconnect();
      visibility?.disconnect();
      const fresh = canvas.cloneNode(false);
      canvas.replaceWith(fresh);
      canvas = fresh;
      width = height = 0;
    }
    const ctx = canvas.getContext('2d', { alpha: true });
    if (!ctx) return;
    gpu = false;
    mesh = casting(144, 48);
    paint = software(ctx, mesh, material);
    observe();
  }
  function start() {
    material = studio();
    let gl;
    try {
      gl = canvas.getContext('webgl', { alpha: true, antialias: true, powerPreference: 'low-power' });
      if (gl) {
        mesh = casting(224, 72);
        paint = webgl(gl, mesh, material);
      }
    } catch {
      paint = null;
    }
    if (!paint) return useCanvas(!!gl);
    gpu = true;
    canvas.addEventListener('webglcontextlost', () => useCanvas(true), { once: true });
    observe();
  }

  window.addEventListener('orbit:state', ({ detail = {} }) => {
    status = detail.status || 'idle';
    const workers = clamp((Number(detail.activeAgents) || 0) / 4);
    const progress = detail.totalAgents > 0
      ? clamp((Number(detail.completedAgents) || 0) / detail.totalAgents)
      : clamp(Number(detail.progress) || 0);
    target = working.has(status) ? .55 + .31 * workers + .14 * progress : 0;
    const next = Object.hasOwn(settled, status) ? settled[status] : neutral;
    if (next !== color) {
      color = next;
      refresh();
    }
  });
  window.addEventListener('orbit:motion', ({ detail }) => {
    enabled = detail?.enabled !== false;
    refresh();
  });
  reduced.addEventListener('change', refresh);
  document.addEventListener('visibilitychange', refresh);
  window.addEventListener('resize', resize, { passive: true });
  requestAnimationFrame(start);
})();
