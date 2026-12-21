//! Both rendering backends share the optical controls and SVG noise.
#[cfg(target_os = "macos")]
pub(crate) mod metal;
#[cfg(target_os = "macos")]
mod shader;
use super::{
    appearance,
    optics::{self, Optics},
    turbulence,
};
use eframe::{
    egui::{self, Color32, Context, Painter, Rect},
    egui_glow,
    glow::{self, HasContext},
};
use std::{cell::RefCell, sync::Arc};

// The supported, fixed SVG subset is evaluated as texture generation followed
// by GPU sampling. The smooth droplet and spectral optics are applied to that
// same sampling coordinate, so this never requires an embedded web browser.
const FILTER: &str = r#"<svg xmlns="http://www.w3.org/2000/svg">
<filter id="studio-liquid" color-interpolation-filters="sRGB">
  <feTurbulence type="fractalNoise" baseFrequency="0.022 0.031" numOctaves="3" seed="23" result="ripples"/>
  <feDisplacementMap in="SourceGraphic" in2="ripples" scale="8" xChannelSelector="R" yChannelSelector="G"/>
</filter></svg>"#;
const MAP: usize = 256;
struct Filter {
    frequency: [f32; 2],
    octaves: u32,
    seed: i32,
    scale: f32,
}
fn parse_filter(svg: &str) -> Option<Filter> {
    use xml::reader::{EventReader, XmlEvent};
    let mut noise = None;
    let mut displacement = None;
    for event in EventReader::from_str(svg) {
        if let XmlEvent::StartElement {
            name, attributes, ..
        } = event.ok()?
        {
            let attr = |key: &str| {
                attributes
                    .iter()
                    .find(|a| a.name.local_name == key)
                    .map(|a| a.value.as_str())
            };
            match name.local_name.as_str() {
                "svg" | "filter" => (),
                "feTurbulence" if noise.is_none() && attr("type")? == "fractalNoise" => {
                    let mut parts = attr("baseFrequency")?.split_whitespace();
                    let freq: [f32; 2] = [parts.next()?.parse().ok()?, parts.next()?.parse().ok()?];
                    let oct = attr("numOctaves")?.parse().ok()?;
                    if parts.next().is_some()
                        || !freq.iter().all(|n| (0.0..=1.0).contains(n))
                        || !(1..=8).contains(&oct)
                    {
                        return None;
                    }
                    noise = Some((
                        attr("result")?.to_owned(),
                        freq,
                        oct,
                        attr("seed")?.parse().ok()?,
                    ));
                }
                "feDisplacementMap"
                    if displacement.is_none()
                        && attr("in")? == "SourceGraphic"
                        && attr("in2")? == noise.as_ref()?.0
                        && attr("xChannelSelector")? == "R"
                        && attr("yChannelSelector")? == "G" =>
                {
                    displacement = Some(attr("scale")?.parse::<f32>().ok()?);
                }
                _ => return None,
            }
        }
    }
    let (_, frequency, octaves, seed) = noise?;
    let scale = displacement.filter(|v| (0.0..=64.0).contains(v))?;
    Some(Filter {
        frequency,
        octaves,
        seed,
        scale,
    })
}
const VERTEX: &str = r#"#version 150
void main(){
    gl_Position=vec4(gl_VertexID==1?3.:-1.,gl_VertexID==2?3.:-1.,0.,1.);
}"#;
const FRAGMENT: &str = r#"#version 150
uniform sampler2D backdrop;
uniform sampler2D turbulenceMap;
uniform vec4 boxPx;      // unclipped bottom-left, extent
uniform vec4 sourcePx;   // copied origin, valid extent
uniform vec4 dye;        // sRGB and radius (points)
uniform vec4 lens;       // light, refraction, depth, dispersion
uniform vec4 finish;     // frost, splay, points-to-pixels, feDisplacementMap scale
uniform vec3 style;      // mode (0 toolbar, 1 glass, 2 button), dark palette, tint
out vec4 outColor;
float bell(float x){return exp(-x*x);}
vec3 field(vec2 p,vec2 size){
    // Two diffuse lights within the opaque toolbar. Sample only this field
    // under controls, so neither the desktop nor a PDF can colour captions.
    vec2 uv=vec2(p.x/size.x,1.-p.y/size.y);
    float v=.5+.5*cos(4.4*uv.x+1.4*uv.y);
    float left=bell(length((uv-vec2(.045,-.06))*vec2(4.9,1.42)));
    float right=bell(length((uv-vec2(.95,.12))*vec2(4.55,1.35)));
    float light=(.55+.45*lens.x)*(.75*left+.94*right);
    float line=uv.y+.2*sin(5.1*uv.x)-.27;
    vec3 pearl=mix(vec3(.837,.844,.865),vec3(.931,.921,.912),v);
    vec3 ink=mix(vec3(.127,.131,.15),vec3(.206,.207,.22),v);
    vec3 base=mix(pearl,ink,style.y);
    return mix(base,dye.rgb,light)+lens.x*(.044*bell(4.*line)+.026*bell(18.*line));
}
vec3 readAt(vec2 xy){
    vec2 s=clamp(xy-sourcePx.xy,vec2(.5),sourcePx.zw-.5);
    return texture(backdrop,s/vec2(textureSize(backdrop,0))).rgb;
}
vec3 frosted(vec2 xy,float b){
    if(b<.06) return readAt(xy);
    vec2 d=vec2(b,0.);
    vec2 a=vec2(.71,.71)*b;
    return .24*readAt(xy)
        +.12*(readAt(xy+d)+readAt(xy-d)+readAt(xy+d.yx)+readAt(xy-d.yx))
        +.07*(readAt(xy+a)+readAt(xy-a)+readAt(xy+vec2(a.x,-a.y))+readAt(xy+vec2(-a.x,a.y)));
}
void main(){
    float pp=finish.z;
    vec2 extent=boxPx.zw/pp;
    vec2 local=(gl_FragCoord.xy-boxPx.xy)/pp;
    if(style.x<.5){outColor=vec4(field(local,extent),1.);return;}
    vec2 halfSize=extent*.5;
    vec2 p=local-halfSize;
    float r=clamp(dye.w,.5,min(halfSize.x,halfSize.y));
    // Rounded-rectangle signed distance and analytic outward unit normal.
    vec2 q=abs(p)-(halfSize-r);
    vec2 corner=max(q,vec2(0.));
    float l=length(corner);
    float inside=r-l-min(max(q.x,q.y),0.);
    // Integrate the silhouette and its specular rim in device pixels. Inset
    // the transition so the viewport never cuts off the outer half. Use the
    // projected pixel width on diagonals, not a hard step at the corner.
    float pixel=1./pp;
    float footprint=clamp(fwidth(inside),pixel,1.415*pixel);
    float aa=.84*footprint;
    float coverage=smoothstep(.5*pixel-aa,.5*pixel+aa,inside);
    if(coverage<=0.) discard;
    inside=max(0.,inside);
    vec2 n=sign(p)*(l>.001?corner/l:(q.x>q.y?vec2(1.,0.):vec2(0.,1.)));
    float shortAxis=min(halfSize.x,halfSize.y);
    float span=mix(.16,.95,finish.y)*min(shortAxis,42.);
    float rim=1.-smoothstep(0.,max(span,.8),inside);
    float bend=rim*(.77+.23*rim);
    // SVG feDisplacementMap: P' = P + scale * (channel - 0.5).
    vec2 rg=texture(turbulenceMap,vec2(local.x,extent.y-local.y)/vec2(textureSize(turbulenceMap,0))).rg;
    vec2 warp=(rg-.5)*vec2(1.,-1.)*finish.w*(.05+.95*rim);
    float thickness=min(shortAxis,32.)*(.22+.92*lens.z);
    vec2 bulge=p*min(vec2(1.),vec2(50.)/halfSize)*(.028+.14*lens.z);
    vec2 hit=gl_FragCoord.xy+pp*lens.y*(warp-bulge-thickness*bend*n);
    vec2 split=n*(pp*lens.w*(.58+.16*min(shortAxis,28.))*bend);
    // Frosted cores are fully opaque under lettering and text fields.
    // The thin optical rim is the only part that samples the layer below.
    bool sheet=style.z>.79;
    vec2 uv=local/extent;
    float sheen=bell(length((uv-vec2(.15,1.))*vec2(2.3,3.8)));
    vec3 base=dye.rgb+vec3(.034,.025,.019)*lens.x*sheen;
    if(sheet && inside>=span){outColor=vec4(base,1.);return;}
    float blur=pp*(finish.x*finish.x*6.5+(sheet?1.65:0.));
    vec3 src=frosted(hit,blur);
    if(lens.w>0. && bend>.002){
        src.r=frosted(hit-split,blur).r;
        src.b=frosted(hit+split,blur).b;
    }
    // Preserve foreground contrast over busy PDF pages without tinting the page.
    bool button=style.x>1.5 && style.x<2.5;
    float opacity=clamp(style.z+.18*finish.x-.24*rim,.12,.91);
    if(sheet) opacity=1.-.23*rim*rim;
    vec3 col=mix(src,base,opacity);
    float facing=dot(n,vec2(-.55,.835));
    // A subpixel highlight must fade and widen together. This avoids
    // alternating dark and bright steps on near-horizontal arcs at 1x.
    float lipWidth=sqrt(.40+.23*footprint*footprint);
    float lip=bell((inside-.99)/lipWidth)*(.632/lipWidth);
    float inner=bell((inside-2.65)*.78);
    float glow=pow(max(0.,facing),3.)+.66*pow(max(0.,-facing),5.);
    float spec=lens.x*(lip*(.28+.58*glow)+.10*rim*glow+.05*rim*bell((p.y/halfSize.y-.7)*3.));
    if(button) {
        // A single, fine bevel. Keep the actual refracted RGB samples, but
        // avoid stacking a synthetic rainbow, black stroke and bright lip
        // on small controls. Maintain separation even at zero light.
        float bevelWidth=sqrt(.30+.42*footprint*footprint);
        float bevel=1.-smoothstep(1.10-bevelWidth,1.10+bevelWidth,inside);
        float highlight=.5+.5*facing;
        float outline=mix(.14,.55,highlight);
        vec3 lineColor=mix(vec3(.48,.43,.39),vec3(1.,.992,.98),.32+.68*highlight);
        if(style.y>.5) lineColor=vec3(1.,.976,.94);
        float veil=bell((p.y/halfSize.y-.73)*2.1);
        col+=vec3(.055,.052,.05)*veil*(.25+.75*lens.x);
        col*=1.-.052*lens.z*(1.-highlight)*rim;
        col=mix(col,lineColor,bevel*outline);
        col=mix(col,vec3(1.),lens.x*(.36*glow*lip+.12*glow*rim));
    }else{
    col=mix(col,vec3(1.),clamp(spec,0.,.94));
    col*=1.-lens.z*(.11*inner*(.58-.38*facing)+.052*rim);
    vec3 spectrum=cos(vec3(0.,2.094,4.189)+3.6*inside+4.*facing);
    col+=lens.w*spectrum*(.043*inner+.022*lip)*rim;
    }
    outColor=vec4(clamp(col,0.,1.)*coverage,coverage);
}"#;

// Pipeline lives on eframe's GL event thread. Two bounded scratch textures:
// one snapshot of the top material shared by all its buttons, one for each
// currently drawn floating control. No texture per document or per button.
struct Atlas {
    id: glow::Texture,
    size: [i32; 2],
    area: [i32; 4],
}
fn within([a, b, c, d]: [i32; 4], [x, y, w, h]: [i32; 4]) -> bool {
    x >= a && y >= b && x + w <= a + c && y + h <= b + d
}
impl Atlas {
    fn new(id: glow::Texture) -> Self {
        Self {
            id,
            size: [0; 2],
            area: [0; 4],
        }
    }
    unsafe fn copy(&mut self, gl: &glow::Context, area: [i32; 4]) {
        let [x, y, w, h] = area;
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(self.id));
        if self.size[0] < w
            || self.size[1] < h
            || self.size[0] > 4 * w.max(512)
            || self.size[1] > 4 * h.max(128)
        {
            self.size = [(w + 63) / 64 * 64, (h + 31) / 32 * 32];
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                self.size[0],
                self.size[1],
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
        }
        gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, x, y, w, h);
        self.area = area;
    }
    fn contains(&self, area: [i32; 4]) -> bool {
        within(self.area, area)
    }
}
struct Pipeline {
    program: glow::Program,
    vao: glow::VertexArray,
    noise: glow::Texture,
    scale: f32,
    toolbar: Atlas,
    scratch: Atlas,
    locations: [Option<glow::UniformLocation>; 6],
}
unsafe fn program(gl: &glow::Context) -> Result<glow::Program, String> {
    let program = gl.create_program()?;
    for (stage, src) in [
        (glow::VERTEX_SHADER, VERTEX),
        (glow::FRAGMENT_SHADER, FRAGMENT),
    ] {
        let sh = match gl.create_shader(stage) {
            Ok(s) => s,
            Err(e) => {
                gl.delete_program(program);
                return Err(e);
            }
        };
        gl.shader_source(sh, src);
        gl.compile_shader(sh);
        if !gl.get_shader_compile_status(sh) {
            let err = gl.get_shader_info_log(sh);
            gl.delete_shader(sh);
            gl.delete_program(program);
            return Err(err);
        }
        gl.attach_shader(program, sh);
        gl.delete_shader(sh);
    }
    gl.link_program(program);
    if !gl.get_program_link_status(program) {
        let e = gl.get_program_info_log(program);
        gl.delete_program(program);
        return Err(e);
    }
    Ok(program)
}
impl Pipeline {
    unsafe fn new(gl: &glow::Context) -> Result<Self, String> {
        let filter = parse_filter(FILTER).ok_or("Filtro SVG non valido")?;
        let prog = program(gl)?;
        let vao = match gl.create_vertex_array() {
            Ok(v) => v,
            Err(e) => {
                gl.delete_program(prog);
                return Err(e);
            }
        };
        let mut textures = Vec::new();
        for index in 0..3 {
            let tex = match gl.create_texture() {
                Ok(tex) => tex,
                Err(e) => {
                    for t in textures {
                        gl.delete_texture(t)
                    }
                    gl.delete_vertex_array(vao);
                    gl.delete_program(prog);
                    return Err(e);
                }
            };
            textures.push(tex);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            for name in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, name, glow::LINEAR as i32);
            }
            for name in [glow::TEXTURE_WRAP_S, glow::TEXTURE_WRAP_T] {
                gl.tex_parameter_i32(
                    glow::TEXTURE_2D,
                    name,
                    if index == 0 {
                        glow::MIRRORED_REPEAT
                    } else {
                        glow::CLAMP_TO_EDGE
                    } as i32,
                );
            }
            if index == 0 {
                let pixels =
                    turbulence::fractal_map(MAP, filter.frequency, filter.octaves, filter.seed);
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::RGBA8 as i32,
                    MAP as i32,
                    MAP as i32,
                    0,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(&pixels)),
                );
            }
        }
        gl.bind_texture(glow::TEXTURE_2D, None);
        gl.use_program(Some(prog));
        gl.uniform_1_i32(gl.get_uniform_location(prog, "backdrop").as_ref(), 0);
        gl.uniform_1_i32(gl.get_uniform_location(prog, "turbulenceMap").as_ref(), 1);
        gl.use_program(None);
        let locations = ["boxPx", "sourcePx", "dye", "lens", "finish", "style"]
            .map(|s| gl.get_uniform_location(prog, s));
        Ok(Self {
            program: prog,
            vao,
            noise: textures[0],
            scale: filter.scale,
            toolbar: Atlas::new(textures[1]),
            scratch: Atlas::new(textures[2]),
            locations,
        })
    }
    unsafe fn free(self, gl: &glow::Context) {
        for id in [self.noise, self.toolbar.id, self.scratch.id] {
            gl.delete_texture(id)
        }
        gl.delete_vertex_array(self.vao);
        gl.delete_program(self.program);
    }
    unsafe fn draw(&mut self, gl: &glow::Context, info: egui::PaintCallbackInfo, params: Params) {
        let v = info.viewport_in_pixels();
        let area = [v.left_px, v.from_bottom_px, v.width_px, v.height_px];
        if v.width_px <= 0 || v.height_px <= 0 {
            return;
        }
        let pp = info.pixels_per_point;
        let r = info.viewport;
        let sw = info.screen_size_px[1] as f32;
        let Optics {
            light,
            refraction,
            depth,
            dispersion,
            frost,
            splay,
            ..
        } = params.settings;
        let [red, green, blue, _] = params.color.to_srgba_unmultiplied();
        let u = &self.locations;
        gl.use_program(Some(self.program));
        gl.bind_vertex_array(Some(self.vao));
        gl.uniform_4_f32(
            u[0].as_ref(),
            r.left() * pp,
            sw - r.bottom() * pp,
            r.width() * pp,
            r.height() * pp,
        );
        gl.uniform_4_f32(
            u[2].as_ref(),
            red as f32 / 255.,
            green as f32 / 255.,
            blue as f32 / 255.,
            params.radius,
        );
        gl.uniform_4_f32(u[3].as_ref(), light, refraction, depth, dispersion);
        gl.uniform_4_f32(u[4].as_ref(), frost, splay, pp, self.scale);
        gl.uniform_3_f32(
            u[5].as_ref(),
            params.kind as u8 as f32,
            f32::from(params.dark),
            params.tint,
        );
        gl.active_texture(glow::TEXTURE1);
        gl.bind_texture(glow::TEXTURE_2D, Some(self.noise));
        gl.active_texture(glow::TEXTURE0);
        if params.kind == Surface::Toolbar {
            gl.bind_texture(glow::TEXTURE_2D, Some(self.noise));
        } else {
            // Menus and the inspector must sample their own layer, even when
            // dragged right over the toolbar.
            let source = if params.chrome && self.toolbar.contains(area) {
                &self.toolbar
            } else {
                self.scratch.copy(gl, area);
                &self.scratch
            };
            gl.bind_texture(glow::TEXTURE_2D, Some(source.id));
            let [x, y, w, h] = source.area.map(|i| i as f32);
            gl.uniform_4_f32(u[1].as_ref(), x, y, w, h);
        }
        gl.draw_arrays(glow::TRIANGLES, 0, 3);
        if params.kind == Surface::Toolbar {
            self.toolbar.copy(gl, area)
        }
        gl.bind_texture(glow::TEXTURE_2D, None);
        gl.active_texture(glow::TEXTURE1);
        gl.bind_texture(glow::TEXTURE_2D, None);
        gl.active_texture(glow::TEXTURE0);
        gl.bind_vertex_array(None);
        gl.use_program(None);
        // egui_glow rebinds its own program, viewport and VAO after the callback.
    }
}
#[derive(Clone, Copy)]
#[repr(u8)]
#[derive(PartialEq)]
enum Surface {
    Toolbar,
    Glass,
    Button,
    Sample,
}
#[derive(Clone, Copy)]
struct Params {
    settings: Optics,
    radius: f32,
    color: Color32,
    dark: bool,
    kind: Surface,
    chrome: bool,
    tint: f32,
}
thread_local! {
    static GPU:RefCell<Option<Result<Pipeline,String>>>=const{RefCell::new(None)};
}
pub(super) fn prepare(gl: Option<&glow::Context>) {
    let Some(gl) = gl else { return };
    GPU.with_borrow_mut(|s| {
        // SAFETY: eframe makes the single root window context current for update.
        let result = s.get_or_insert_with(|| {
            unsafe { Pipeline::new(gl) }
                .inspect_err(|e| eprintln!("Lenti Liquid Glass non disponibili. {e}"))
        });
        if let Ok(p) = result {
            p.toolbar.area = [0; 4];
        }
    });
}
pub(super) fn destroy(gl: Option<&glow::Context>) {
    if let Some(gl) = gl {
        GPU.with_borrow_mut(|s| {
            // SAFETY: eframe calls this before destroying our GL context.
            if let Some(Ok(p)) = s.take() {
                unsafe { p.free(gl) }
            }
        });
    }
}
pub(super) fn available(ctx: &Context) -> bool {
    if !appearance::optical(ctx) {
        return false;
    }
    #[cfg(target_os = "macos")]
    if crate::metal::active(ctx) {
        return metal::available();
    }
    GPU.with_borrow(|s| matches!(s, Some(Ok(_))))
}
fn shape(p: &Painter, rect: Rect, radius: f32, fill: Color32, kind: Surface) -> egui::Shape {
    let ctx = p.ctx();
    let colors = appearance::palette(ctx);
    let chrome = p.layer_id().order == egui::Order::Background && rect.bottom() <= 178.;
    let tint = if kind == Surface::Sample {
        0.30
    } else if !chrome {
        1.0
    } else if fill == colors.selected {
        0.77
    } else if fill == colors.hover {
        0.65
    } else {
        0.44
    };
    let params = Params {
        settings: optics::current(ctx),
        radius,
        color: fill,
        dark: appearance::dark(ctx),
        kind,
        chrome,
        tint,
    };
    #[cfg(target_os = "macos")]
    if metal::available() {
        return metal::shape(rect, params);
    }
    egui::Shape::Callback(egui::PaintCallback {
        rect,
        callback: Arc::new(egui_glow::CallbackFn::new(move |info, painter| {
            GPU.with_borrow_mut(|s| {
                // SAFETY: the callback runs on the same thread, before foreground
                // text is painted, with the GL viewport and scissor set by egui.
                if let Some(Ok(renderer)) = s {
                    unsafe { renderer.draw(painter.gl(), info, params) }
                }
            });
        })),
    })
}
pub(super) fn toolbar(p: &Painter, r: Rect) {
    if available(p.ctx()) {
        // Use the active accent on every frame, including the snapshot from
        // which the glass controls refract their edge colours.
        let tint = optics::current(p.ctx())
            .accent
            .reflection(appearance::dark(p.ctx()));
        p.add(shape(p, r, 0., tint, Surface::Toolbar));
    }
}
pub(super) fn button(p: &Painter, r: Rect, radius: f32, fill: Color32) -> bool {
    draw_surface(p, r, radius, fill, Surface::Button)
}
pub(super) fn sample(p: &Painter, r: Rect, radius: f32, fill: Color32) -> bool {
    draw_surface(p, r, radius, fill, Surface::Sample)
}
pub(super) fn paint(p: &Painter, r: Rect, radius: f32, fill: Color32) -> bool {
    draw_surface(p, r, radius, fill, Surface::Glass)
}
fn draw_surface(p: &Painter, r: Rect, radius: f32, fill: Color32, kind: Surface) -> bool {
    if !available(p.ctx()) || r.width() < 4. || r.height() < 4. {
        return false;
    }
    if p.is_visible() && p.clip_rect().intersects(r) {
        p.add(shape(p, r, radius, fill, kind));
    }
    true
}
pub(super) fn underlay(p: &Painter, r: Rect, radius: f32, fill: Color32) -> egui::Shape {
    shape(p, r, radius, fill, Surface::Glass)
}
/// Menu content is measured by egui before filling the reserved material
/// slot. Shortcuts and hit boxes retain the system menu's original spacing.
pub(super) fn menu(ui: &egui::Ui, popup: egui::Popup<'_>, content: impl FnOnce(&mut egui::Ui)) {
    let mut surface = Sheet::new(ui.ctx(), appearance::popup(ui));
    if let Some(result) = popup.frame(surface.frame).show(|ui| {
        surface.begin(ui);
        content(ui);
    }) {
        surface.finish(result.response.rect);
    }
}

pub(super) fn menu_area(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    let mut surface = Sheet::new(ui.ctx(), appearance::popup(ui));
    let rect = surface
        .frame
        .show(ui, |ui| {
            surface.begin(ui);
            content(ui);
        })
        .response
        .rect;
    surface.finish(rect);
}

/// Reserve the optical pass before the content layout. Only once the window
/// has its final bounds can we paint that slot. No new widgets or hit regions.
pub(super) struct Sheet {
    pub(super) frame: egui::Frame,
    radius: f32,
    slot: Option<(Painter, egui::layers::ShapeIdx)>,
}
impl Sheet {
    pub(super) fn new(ctx: &Context, mut frame: egui::Frame) -> Self {
        let radius = frame.corner_radius.nw as f32;
        if available(ctx) {
            frame.fill = Color32::TRANSPARENT;
        }
        Self {
            frame,
            radius,
            slot: None,
        }
    }
    pub(super) fn begin(&mut self, ui: &mut egui::Ui) {
        super::preferences::form_style(ui);
        if available(ui.ctx()) && ui.is_visible() {
            let mut p = ui.painter().clone();
            p.set_clip_rect(ui.ctx().content_rect());
            let idx = p.add(egui::Shape::Noop);
            self.slot = Some((p, idx));
        }
    }
    pub(super) fn finish(self, rect: Rect) {
        if let Some((p, idx)) = self.slot {
            p.set(
                idx,
                underlay(&p, rect, self.radius, appearance::palette(p.ctx()).panel),
            );
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn svg_wires_noise_to_the_expected_channels() {
        let f = parse_filter(FILTER).unwrap();
        assert_eq!(f.frequency, [0.022, 0.031]);
        assert_eq!(f.octaves, 3);
        assert_eq!(f.scale, 8.);
        assert!(parse_filter(&FILTER.replace("in2=\"ripples\"", "in2=\"missing\"")).is_none());
        assert!(
            parse_filter(&FILTER.replace("xChannelSelector=\"R\"", "xChannelSelector=\"A\""))
                .is_none()
        );
        assert!(parse_filter(&FILTER.replace("scale=\"8\"", "scale=\"NaN\"")).is_none());
    }
    #[test]
    fn snapshot_must_contain_the_whole_control() {
        let a = [2, 10, 40, 50];
        let b = |area| within(a, area);
        assert!(b([2, 10, 40, 50]));
        assert!(!b([3, 10, 40, 50]));
        assert!(!b([1, 10, 1, 1]));
    }
}
