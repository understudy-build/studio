pub const MIPMAP_WGSL: &str = r#"
struct VsOut {
  @builtin(position) pos: vec4<f32>,
  @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
  var positions = array<vec2<f32>, 3>(
    vec2<f32>(-1.0, -1.0),
    vec2<f32>( 3.0, -1.0),
    vec2<f32>(-1.0,  3.0),
  );
  let p = positions[vid];
  var out: VsOut;
  out.pos = vec4<f32>(p, 0.0, 1.0);
  out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
  return out;
}

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_samp: sampler;

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  return textureSample(src_tex, src_samp, in.uv);
}
"#;

pub const SCENE_WGSL: &str = r#"
struct VsOut {
  @builtin(position) pos: vec4<f32>,
  @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
  var positions = array<vec2<f32>, 3>(
    vec2<f32>(-1.0, -1.0),
    vec2<f32>( 3.0, -1.0),
    vec2<f32>(-1.0,  3.0),
  );
  let p = positions[vid];
  var out: VsOut;
  out.pos = vec4<f32>(p, 0.0, 1.0);
  out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
  return out;
}

struct SceneUniforms {
  cam_pos: vec4<f32>,        // xyz = pos, w = tan_half_vfov
  cam_right: vec4<f32>,      // xyz = right, w = res_x
  cam_up: vec4<f32>,         // xyz = up, w = res_y
  cam_fwd: vec4<f32>,        // xyz = forward, w = lid_tilt_rad
  screen_dims: vec4<f32>,    // x = screen_w_m, y = screen_h_m, z = lid_w_m, w = lid_h_m
  bezel_dims: vec4<f32>,     // x = bezel_top_m, y = bezel_bot_m, z = edge_m, w = chrome_frac
  corners: vec4<f32>,        // x = scr_r_top_m, y = scr_r_bot_m, z = lid_r_top_m, w = lid_r_bot_m
  page_params: vec4<f32>,    // x = scroll_pt, y = page_view_h_pt, z = page_total_h_pt, w = screen_bright
  env_params: vec4<f32>,     // x = hdri_rot, y = hdri_exposure, z = glare, w = unused
};

@group(0) @binding(0) var<uniform> u: SceneUniforms;
@group(0) @binding(1) var page_tex: texture_2d<f32>;
@group(0) @binding(2) var chrome_tex: texture_2d<f32>;
@group(0) @binding(3) var hdri_tex: texture_2d<f32>;
@group(0) @binding(4) var aniso_samp: sampler;
@group(0) @binding(5) var hdri_samp: sampler;

struct SceneOut {
  @location(0) color: vec4<f32>,
  @location(1) depth: f32,
};

const PI: f32 = 3.14159265359;

fn sample_hdri(dir: vec3<f32>, lod: f32) -> vec3<f32> {
  let ca = cos(u.env_params.x);
  let sa = sin(u.env_params.x);
  let d = vec3<f32>(ca * dir.x - sa * dir.z, dir.y, sa * dir.x + ca * dir.z);
  let hu = atan2(d.z, d.x) / (2.0 * PI) + 0.5;
  let hv = acos(clamp(d.y, -1.0, 1.0)) / PI;
  let c = textureSampleLevel(hdri_tex, hdri_samp, vec2<f32>(hu, hv), lod).rgb * u.env_params.y;
  return c / (vec3<f32>(1.0) + c * 0.65);
}

fn sd_round_rect(p: vec2<f32>, b: vec2<f32>, r: vec4<f32>) -> f32 {
  var rr = select(r.zw, r.xy, p.x > 0.0);
  let rad = select(rr.y, rr.x, p.y > 0.0);
  let q = abs(p) - b + vec2<f32>(rad);
  return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - rad;
}

@fragment
fn fs_main(in: VsOut) -> SceneOut {
  let aspect = u.cam_right.w / u.cam_up.w;
  let ndc = vec2<f32>(in.uv.x * 2.0 - 1.0, 1.0 - in.uv.y * 2.0);
  let rd = normalize(
    u.cam_right.xyz * (ndc.x * aspect * u.cam_pos.w) +
    u.cam_up.xyz * (ndc.y * u.cam_pos.w) +
    u.cam_fwd.xyz
  );
  let ro = u.cam_pos.xyz;

  let tilt = u.cam_fwd.w;
  let ct = cos(tilt);
  let st = sin(tilt);
  let sx = vec3<f32>(1.0, 0.0, 0.0);
  let sy = vec3<f32>(0.0, ct, -st);
  let sn = vec3<f32>(0.0, st, ct);

  let denom = dot(rd, sn);
  let t = -dot(ro, sn) / select(denom, -1e-5, abs(denom) < 1e-5);

  let hit = ro + rd * max(t, 0.0);
  let lx = dot(hit, sx);
  let ly = dot(hit, sy);

  let sw = u.screen_dims.x;
  let sh = u.screen_dims.y;
  let lw = u.screen_dims.z;
  let lh = u.screen_dims.w;
  let edge = u.bezel_dims.z;

  let su = clamp(lx / sw + 0.5, 0.0, 1.0);
  let sv = clamp(0.5 - ly / sh, 0.0, 1.0);
  let chrome_frac = u.bezel_dims.w;

  // Evaluate texture gradients in uniform control flow for crisp mipmap/aniso filtering
  let chrome_v = clamp(sv / max(chrome_frac, 1e-4), 0.0, 1.0);
  let page_view_frac = clamp((sv - chrome_frac) / max(1.0 - chrome_frac, 1e-4), 0.0, 1.0);
  let page_y = u.page_params.x + page_view_frac * u.page_params.y;
  let pv = clamp(page_y / max(u.page_params.z, 1.0), 0.0, 1.0);

  let chrome_srgb = textureSample(chrome_tex, aniso_samp, vec2<f32>(su, chrome_v)).rgb;
  let page_srgb = textureSample(page_tex, aniso_samp, vec2<f32>(su, pv)).rgb;

  var out: SceneOut;

  if (denom >= -1e-5 || t <= 0.0) {
    out.color = vec4<f32>(sample_hdri(rd, 5.5), 1.0);
    out.depth = 3.0;
    return out;
  }

  let depth_z = dot(hit - ro, u.cam_fwd.xyz);

  let d_screen = sd_round_rect(
    vec2<f32>(lx, ly),
    vec2<f32>(sw * 0.5, sh * 0.5),
    vec4<f32>(u.corners.x, u.corners.y, u.corners.x, u.corners.y),
  );
  let lid_offset = vec2<f32>(0.0, (u.bezel_dims.x - u.bezel_dims.y) * 0.5);
  let d_lid = sd_round_rect(
    vec2<f32>(lx, ly) - lid_offset,
    vec2<f32>(lw * 0.5, lh * 0.5),
    vec4<f32>(u.corners.z, u.corners.w, u.corners.z, u.corners.w),
  );
  let d_glass = sd_round_rect(
    vec2<f32>(lx, ly) - lid_offset,
    vec2<f32>(lw * 0.5 - edge, lh * 0.5 - edge),
    vec4<f32>(max(u.corners.z - edge, 0.0), max(u.corners.w - edge, 0.0), max(u.corners.z - edge, 0.0), max(u.corners.w - edge, 0.0)),
  );

  if (d_lid > 0.0) {
    out.color = vec4<f32>(sample_hdri(rd, 5.5), 1.0);
    out.depth = 3.0;
    return out;
  }

  let v_dir = -rd;
  let r_dir = reflect(-v_dir, sn);
  let ndotv = clamp(dot(sn, v_dir), 0.0, 1.0);
  let fresnel = 0.025 + 0.35 * pow(1.0 - ndotv, 4.5);
  let glare = u.env_params.z;
  let glass_refl = (sample_hdri(r_dir, 4.8) * 0.65 + sample_hdri(r_dir, 6.8) * 0.35) * fresnel * glare;
  let wide_refl = sample_hdri(r_dir, 7.5) * (0.004 * glare);

  if (d_glass > 0.0) {
    let metal_refl = sample_hdri(r_dir, 3.8) * vec3<f32>(0.55, 0.56, 0.58);
    out.color = vec4<f32>(metal_refl, 1.0);
    out.depth = depth_z;
    return out;
  }

  let bezel_col = vec3<f32>(0.003, 0.003, 0.004) + glass_refl * 1.4 + wide_refl;
  if (d_screen > 0.0) {
    out.color = vec4<f32>(bezel_col, 1.0);
    out.depth = depth_z;
    return out;
  }

  let srgb = select(page_srgb, chrome_srgb, sv < chrome_frac);
  let linear_screen = pow(max(srgb, vec3<f32>(0.0)), vec3<f32>(2.2)) * u.page_params.w;
  let view_falloff = mix(0.90, 1.0, pow(ndotv, 0.3));
  let screen_col = linear_screen * view_falloff + glass_refl + wide_refl;
  let edge_aa = smoothstep(0.0, -0.00018, d_screen);

  out.color = vec4<f32>(mix(bezel_col, screen_col, edge_aa), 1.0);
  out.depth = depth_z;
  return out;
}
"#;

pub const DOF_WGSL: &str = r#"
struct VsOut {
  @builtin(position) pos: vec4<f32>,
  @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
  var positions = array<vec2<f32>, 3>(
    vec2<f32>(-1.0, -1.0),
    vec2<f32>( 3.0, -1.0),
    vec2<f32>(-1.0,  3.0),
  );
  let p = positions[vid];
  var out: VsOut;
  out.pos = vec4<f32>(p, 0.0, 1.0);
  out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
  return out;
}

struct DofUniforms {
  res: vec2<f32>,
  focus_dist: f32,
  f_number: f32,
  focal_len: f32,
  max_blur_px: f32,
  frame_seed: f32,
  halation: f32,
};

@group(0) @binding(0) var<uniform> u: DofUniforms;
@group(0) @binding(1) var color_tex: texture_2d<f32>;
@group(0) @binding(2) var depth_tex: texture_2d<f32>;
@group(0) @binding(3) var lin_samp: sampler;

const GOLDEN_ANGLE: f32 = 2.39996323;
const SAMPLES: i32 = 64;

fn compute_coc(s2: f32) -> f32 {
  let s1 = max(u.focus_dist, u.focal_len + 0.015);
  let c_sensor = (u.focal_len * u.focal_len) / (u.f_number * (s1 - u.focal_len)) * abs(s2 - s1) / max(s2, 0.015);
  let c_px = c_sensor * (u.res.y / 0.024);
  return min(c_px, u.max_blur_px);
}

fn hash12(p: vec2<f32>) -> f32 {
  var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
  p3 = p3 + vec3<f32>(dot(p3, vec3<f32>(p3.y, p3.z, p3.x) + vec3<f32>(33.33)));
  return fract((p3.x + p3.y) * p3.z);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  let center_col = textureSampleLevel(color_tex, lin_samp, in.uv, 0.0).rgb;
  let pix = vec2<i32>(clamp(in.pos.xy, vec2<f32>(0.0), u.res - vec2<f32>(1.0)));
  let center_depth = textureLoad(depth_tex, pix, 0).r;
  let center_coc = compute_coc(center_depth);

  let texel = vec2<f32>(1.0) / u.res;
  var acc = center_col;
  var w_sum: f32 = 1.0;

  let gather_radius = max(center_coc, 1.2);
  if (gather_radius > 0.4) {
    let r_step = gather_radius / sqrt(f32(SAMPLES));
    let rot_jitter = hash12(in.pos.xy + vec2<f32>(u.frame_seed * 3.17, 7.13)) * 6.2831853;
    let base_lod = max(0.0, log2(max(r_step * 1.15, 1.0)));

    for (var i: i32 = 1; i <= SAMPLES; i = i + 1) {
      let fi = f32(i) - 0.5;
      let theta = fi * GOLDEN_ANGLE + rot_jitter;
      let r = sqrt(fi) * r_step;
      let offset = vec2<f32>(cos(theta), sin(theta)) * r * texel;
      let uv = clamp(in.uv + offset, vec2<f32>(0.001), vec2<f32>(0.999));

      let s_pix = vec2<i32>(clamp(uv * u.res, vec2<f32>(0.0), u.res - vec2<f32>(1.0)));
      let s_depth = textureLoad(depth_tex, s_pix, 0).r;
      let s_coc = compute_coc(s_depth);
      let sample_lod = min(base_lod + 0.65, max(0.0, log2(max(s_coc * 0.52, 1.0))));
      let s_col = textureSampleLevel(color_tex, lin_samp, uv, sample_lod).rgb;

      let coc_test = select(min(s_coc, center_coc), s_coc, s_depth < center_depth - 0.0015);
      var w = smoothstep(r - 1.5, r + 1.5, coc_test);
      w = w / (0.35 + s_coc * 0.12);

      acc = acc + s_col * w;
      w_sum = w_sum + w;
    }
  }

  var dof_col = acc / w_sum;

  if (u.halation > 0.001) {
    let halo = textureSampleLevel(color_tex, lin_samp, in.uv, 3.2).rgb * 0.55
             + textureSampleLevel(color_tex, lin_samp, in.uv, 4.6).rgb * 0.45;
    dof_col = dof_col + max(halo - vec3<f32>(0.08), vec3<f32>(0.0)) * u.halation;
  }

  return vec4<f32>(dof_col, 1.0);
}
"#;

pub const FINISH_WGSL: &str = r#"
struct VsOut {
  @builtin(position) pos: vec4<f32>,
  @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
  var positions = array<vec2<f32>, 3>(
    vec2<f32>(-1.0, -1.0),
    vec2<f32>( 3.0, -1.0),
    vec2<f32>(-1.0,  3.0),
  );
  let p = positions[vid];
  var out: VsOut;
  out.pos = vec4<f32>(p, 0.0, 1.0);
  out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
  return out;
}

struct FinishUniforms {
  res: vec2<f32>,
  frame_seed: f32,
  grain_strength: f32,
};

@group(0) @binding(0) var<uniform> u: FinishUniforms;
@group(0) @binding(1) var dof_tex: texture_2d<f32>;
@group(0) @binding(2) var lin_samp: sampler;

fn tone_curve(x_in: f32) -> f32 {
  let x = max(x_in, 0.0);
  let toe = x * (0.98 + 0.02 * smoothstep(0.0, 0.10, x));
  let knee: f32 = 0.80;
  if (toe <= knee) {
    return toe;
  }
  let over = toe - knee;
  let headroom: f32 = 0.16;
  return knee + headroom * (1.0 - exp(-over / headroom));
}

fn hash12(p: vec2<f32>) -> f32 {
  var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
  p3 = p3 + vec3<f32>(dot(p3, vec3<f32>(p3.y, p3.z, p3.x) + vec3<f32>(33.33)));
  return fract((p3.x + p3.y) * p3.z);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  let centered = in.uv - vec2<f32>(0.5);
  let r2 = dot(centered, centered);

  let ca_shift = centered * r2 * 0.0018;
  var col = vec3<f32>(
    textureSample(dof_tex, lin_samp, clamp(in.uv + ca_shift, vec2<f32>(0.0), vec2<f32>(1.0))).r,
    textureSample(dof_tex, lin_samp, in.uv).g,
    textureSample(dof_tex, lin_samp, clamp(in.uv - ca_shift, vec2<f32>(0.0), vec2<f32>(1.0))).b,
  );

  col = col * vec3<f32>(1.01, 1.00, 0.99);
  let vig = 1.0 - smoothstep(0.22, 0.82, length(centered)) * 0.18;
  col = col * vig;

  col = vec3<f32>(tone_curve(col.r), tone_curve(col.g), tone_curve(col.b));
  col = col * 0.995 + vec3<f32>(0.003);

  var srgb = pow(clamp(col, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(1.0 / 2.2));

  let g1 = hash12(in.pos.xy + vec2<f32>(u.frame_seed * 17.31, u.frame_seed * 43.17));
  let g2 = hash12(in.pos.xy * 0.73 + vec2<f32>(u.frame_seed * 29.7, u.frame_seed * 11.9));
  let grain = ((g1 + g2) - 1.0) * u.grain_strength;
  srgb = clamp(srgb + vec3<f32>(grain), vec3<f32>(0.0), vec3<f32>(1.0));

  return vec4<f32>(srgb, 1.0);
}
"#;
