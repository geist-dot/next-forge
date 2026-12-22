// NEXT Native scene. Four instance attributes, 16-byte stride.
// Draw six vertices per instance. Second target r32uint is an event picking surface.
struct View {
    camera: mat4x4<f32>,
    time: f32,
    lanes: f32,
    radius: f32,
    selected: u32,
}
@group(0) @binding(0) var<uniform> view: View;
struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) @interpolate(flat) kind: u32,
    @location(2) @interpolate(flat) pick: u32,
}
@vertex
fn timeline(@builtin(vertex_index) v:u32, @location(0) x:f32, @location(1) lane:u32,
            @location(2) kind:u32, @location(3) pick:u32)->Vertex {
    let corners=array<vec2f,6>(vec2f(-1,-1),vec2f(1,-1),vec2f(-1,1),vec2f(-1,1),vec2f(1,-1),vec2f(1,1));
    let uv=corners[v%6u];
    let y=1.0-2.0*(f32(lane)+0.5)/max(view.lanes,1.0);
    let pulse=select(1.0,1.5+0.2*sin(4.0*view.time),view.selected==pick+1u);
    let p=vec2f(1.85*x-0.925,y)+uv*view.radius*pulse;
    return Vertex(view.camera*vec4f(p,0.0,1.0),uv,kind,pick+1u);
}
struct Pixel {
    @location(0) color: vec4f,
    @location(1) object_id: u32,
}
@fragment
fn shade(v:Vertex)->Pixel {
    if (length(v.uv)>1.0) {discard;}
    let c=select(vec3f(0.19,0.75,0.72),vec3f(1.0,0.53,0.15),v.kind==5u||v.kind==11u);
    return Pixel(vec4f(select(c,vec3f(1.0),view.selected==v.pick),1.0),v.pick);
}
