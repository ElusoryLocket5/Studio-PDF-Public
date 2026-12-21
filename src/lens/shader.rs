// Device pixels throughout. The original filter uses upward-positive Y.
pub(super) const GLASS: &str = r#"
struct Lens {
    @location(0) rect:vec4f,
    @location(1) background:vec4f,
    @location(2) dye:vec4f,
    @location(3) optics:vec4f,
    @location(4) finish:vec4f,
    @location(5) style:vec4f,
    @location(6) tint:vec4f,
}
struct Fragment {
    @builtin(position) pos:vec4f,
    @location(0) @interpolate(flat) rect:vec4f,
    @location(1) @interpolate(flat) background:vec4f,
    @location(2) @interpolate(flat) dye:vec4f,
    @location(3) @interpolate(flat) optics:vec4f,
    @location(4) @interpolate(flat) finish:vec4f,
    @location(5) @interpolate(flat) style:vec4f,
    @location(6) @interpolate(flat) tint:vec4f,
}
@group(0) @binding(0) var noise:texture_2d<f32>;
@group(0) @binding(1) var picture:texture_2d<f32>;
@group(0) @binding(2) var linear:sampler;

@vertex fn vertex(l:Lens,@builtin(vertex_index) n:u32)->Fragment{
    let pos=vec4f(select(-1.0,3.0,n==1u),select(-1.0,3.0,n==2u),0.0,1.0);
    return Fragment(pos,l.rect,l.background,l.dye,l.optics,l.finish,l.style,l.tint);
}
fn bell(x:f32)->f32{return exp(-x*x);}
fn field(uv:vec2f,l:Fragment,color:vec3f)->vec3f{
    let v=0.5+0.5*cos(4.4*uv.x+1.4*uv.y);
    let left=bell(length((uv-vec2f(0.045,-0.06))*vec2f(4.9,1.42)));
    let right=bell(length((uv-vec2f(0.95,0.12))*vec2f(4.55,1.35)));
    let light=(0.55+0.45*l.optics.x)*(0.75*left+0.94*right);
    let line=uv.y+0.2*sin(5.1*uv.x)-0.27;
    let pearl=mix(vec3f(0.837,0.844,0.865),vec3f(0.931,0.921,0.912),v);
    let ink=mix(vec3f(0.127,0.131,0.15),vec3f(0.206,0.207,0.22),v);
    let base=mix(pearl,ink,l.style.y);
    return mix(base,color,light)+l.optics.x*(0.044*bell(4.0*line)+0.026*bell(18.0*line));
}
fn readAt(l:Fragment,pt:vec2f)->vec3f{
    var uv=(pt-l.background.xy)/l.background.zw;
    if l.style.w<0.0 {
        return field(clamp(uv,vec2f(0.0),vec2f(1.0)),l,l.tint.rgb);
    }
    if l.style.w==0.0 || any(uv<vec2f(0.0)) || any(uv>vec2f(1.0)) {return l.dye.rgb;}
    switch u32(l.tint.a) {
        case 1u: {uv=vec2f(uv.y,1.0-uv.x);}
        case 2u: {uv=vec2f(1.0)-uv;}
        case 3u: {uv=vec2f(1.0-uv.y,uv.x);}
        default: {}
    }
    let texel=0.5/vec2f(textureDimensions(picture));
    let px=textureSampleLevel(picture,linear,clamp(uv,texel,1.0-texel),0.0);
    return px.rgb+(1.0-px.a);
}
fn frosted(l:Fragment,pt:vec2f,b:f32)->vec3f{
    // Toolbar lighting is already diffuse. Evaluate at the refracted point.
    if b<0.06 || l.style.w<=0.0 {return readAt(l,pt);}
    let d=vec2f(b,0.0);
    let a=vec2f(0.71*b);
    let c=vec2f(a.x,-a.y);
    return 0.24*readAt(l,pt)+0.12*(readAt(l,pt+d)+readAt(l,pt-d)+readAt(l,pt+d.yx)+readAt(l,pt-d.yx))
        +0.07*(readAt(l,pt+a)+readAt(l,pt-a)+readAt(l,pt+c)+readAt(l,pt-c));
}

@fragment fn fragment(l:Fragment)->@location(0) vec4f{
    let pp=l.finish.z;
    let extent=l.rect.zw/pp;
    let xy=(l.pos.xy-l.rect.xy)/pp;
    let local=vec2f(xy.x,extent.y-xy.y);
    let halfSize=extent*0.5;
    let p=local-halfSize;
    let r=clamp(l.dye.w,0.5,max(0.5,min(halfSize.x,halfSize.y)));
    let q=abs(p)-(halfSize-r);
    let corner=max(q,vec2f(0.0));
    let len=length(corner);
    let sd=r-len-min(max(q.x,q.y),0.0);
    let pixel=1.0/pp;
    let footprint=clamp(fwidth(sd),pixel,1.415*pixel);
    if l.style.x<0.5 {return vec4f(field(xy/extent,l,l.dye.rgb),1.0);}
    let aa=0.84*footprint;
    let coverage=smoothstep(0.5*pixel-aa,0.5*pixel+aa,sd);
    if coverage<=0.0 {discard;}
    let inside=max(0.0,sd);
    let axis=select(vec2f(0.0,1.0),vec2f(1.0,0.0),q.x>q.y);
    let n=sign(p)*select(axis,corner/max(0.001,len),len>0.001);
    let shortAxis=min(halfSize.x,halfSize.y);
    let span=mix(0.16,0.95,l.finish.y)*min(shortAxis,42.0);
    let rim=1.0-smoothstep(0.0,max(span,0.8),inside);
    let bend=rim*(0.77+0.23*rim);
    let sheet=l.style.z>0.79;
    let uv=local/extent;
    let sheen=bell(length((uv-vec2f(0.15,1.0))*vec2f(2.3,3.8)));
    let base=l.dye.rgb+vec3f(0.034,0.025,0.019)*l.optics.x*sheen;
    if sheet && inside>=span {return vec4f(base,1.0);}
    let rg=textureSampleLevel(noise,linear,xy/vec2f(textureDimensions(noise)),0.0).rg;
    let flip=vec2f(1.0,-1.0);
    let warp=(rg-0.5)*flip*l.finish.w*(0.05+0.95*rim);
    let thickness=min(shortAxis,32.0)*(0.22+0.92*l.optics.z);
    let bulge=p*min(vec2f(1.0),vec2f(50.0)/halfSize)*(0.028+0.14*l.optics.z);
    let hit=l.pos.xy+flip*pp*l.optics.y*(warp-bulge-thickness*bend*n);
    let split=flip*n*(pp*l.optics.w*(0.58+0.16*min(shortAxis,28.0))*bend);
    let blur=pp*(l.finish.x*l.finish.x*6.5+select(0.0,1.65,sheet));
    var src=frosted(l,hit,blur);
    if l.optics.w>0.0 && bend>0.002 {
        src.r=frosted(l,hit-split,blur).r;
        src.b=frosted(l,hit+split,blur).b;
    }
    let button=l.style.x>1.5 && l.style.x<2.5;
    let opacity=select(clamp(l.style.z+0.18*l.finish.x-0.24*rim,0.12,0.91),1.0-0.23*rim*rim,sheet);
    var col=mix(src,base,opacity);
    let facing=dot(n,vec2f(-0.55,0.835));
    let lipWidth=sqrt(0.40+0.23*footprint*footprint);
    let lip=bell((inside-0.99)/lipWidth)*(0.632/lipWidth);
    let inner=bell((inside-2.65)*0.78);
    let glow=pow(max(0.0,facing),3.0)+0.66*pow(max(0.0,-facing),5.0);
    let spec=l.optics.x*(lip*(0.28+0.58*glow)+0.10*rim*glow+0.05*rim*bell((p.y/halfSize.y-0.7)*3.0));
    if button {
        let bevelWidth=sqrt(0.30+0.42*footprint*footprint);
        let bevel=1.0-smoothstep(1.10-bevelWidth,1.10+bevelWidth,inside);
        let highlight=0.5+0.5*facing;
        let outline=mix(0.14,0.55,highlight);
        let lineColor=select(mix(vec3f(0.48,0.43,0.39),vec3f(1.0,0.992,0.98),0.32+0.68*highlight),vec3f(1.0,0.976,0.94),l.style.y>0.5);
        let veil=bell((p.y/halfSize.y-0.73)*2.1);
        col+=vec3f(0.055,0.052,0.05)*veil*(0.25+0.75*l.optics.x);
        col*=1.0-0.052*l.optics.z*(1.0-highlight)*rim;
        col=mix(col,lineColor,bevel*outline);
        col=mix(col,vec3f(1.0),l.optics.x*(0.36*glow*lip+0.12*glow*rim));
    }else{
        col=mix(col,vec3f(1.0),clamp(spec,0.0,0.94));
        col*=1.0-l.optics.z*(0.11*inner*(0.58-0.38*facing)+0.052*rim);
        let spectrum=cos(vec3f(0.0,2.094,4.189)+3.6*inside+4.0*facing);
        col+=l.optics.w*spectrum*(0.043*inner+0.022*lip)*rim;
    }
    return vec4f(clamp(col,vec3f(0.0),vec3f(1.0))*coverage,coverage);
}
"#;
