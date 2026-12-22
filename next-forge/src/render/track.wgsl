// Instanced signed-distance rectangles. Coordinates are local to the viewport.
struct Out {
    @builtin(position) pos: vec4f,
    @location(0) local: vec2f,
    @location(1) size: vec2f,
    @location(2) color: vec4f,
    @location(3) radius: f32,
}
@vertex fn vs(@builtin(vertex_index) i: u32, @location(0) rect: vec4f, @location(1) color: vec4f, @location(2) dimensions: vec4f) -> Out {
    let uv = array<vec2f,6>(vec2f(0,0),vec2f(1,0),vec2f(0,1),vec2f(1,0),vec2f(1,1),vec2f(0,1))[i];
    let xy = (rect.xy + uv * rect.zw) / dimensions.xy;
    var o: Out;
    o.pos=vec4f(xy.x*2.-1.,1.-xy.y*2.,0.,1.);
    o.local=(uv-0.5)*rect.zw;
    o.size=rect.zw*0.5;
    o.radius=dimensions.z;
    o.color=color;
    return o;
}
@fragment fn fs(p:Out) -> @location(0) vec4f {
    let q=abs(p.local)-p.size+vec2f(p.radius);
    let d=min(max(q.x,q.y),0.)+length(max(q,vec2f(0.)))-p.radius;
    let feather=max(fwidth(d)*0.6,0.15);
    let alpha=1.-smoothstep(-feather,feather,d);
    return vec4f(p.color.rgb,p.color.a*alpha);
}
