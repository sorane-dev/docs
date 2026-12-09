struct View {
    view_proj: mat4x4<f32>,
    section: vec4<f32>,
    selection: vec4<u32>,
}

@group(0) @binding(0) var<uniform> view: View;

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec3<f32>,
    @location(3) @interpolate(flat) express_id: u32,
}

@vertex
fn vertex_main(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec3<f32>,
    @location(3) express_id: u32,
) -> VertexOutput {
    return VertexOutput(view.view_proj * vec4(position, 1.0), position, normal, color, express_id);
}

@fragment
fn fragment_main(in: VertexOutput) -> @location(0) vec4<f32> {
    if view.section.y > 0.0 && in.world_position.x > view.section.x {
        discard;
    }
    let light = normalize(vec3(0.4, 0.8, 0.65));
    let diffuse = 0.35 + 0.65 * max(dot(normalize(in.normal), light), 0.0);
    let selected = in.express_id != 0u && in.express_id == view.selection.x;
    let color = select(in.color, vec3(1.0, 0.46, 0.03), selected);
    return vec4(color * diffuse, 1.0);
}
