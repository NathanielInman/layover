// Turn the hue about the grey axis. This keeps r + g + b, but a saturated
// color turned out of range is clamped afterwards and can end up brighter:
// the limiter measures after the turn and the clamp, as the care pass shows
// it. Shared by `care.wgsl` and `limiter.wgsl`.
fn hue_turn(c: vec3<f32>, a: f32) -> vec3<f32> {
    let k = vec3<f32>(0.57735027);
    let ca = cos(a);
    return c * ca + cross(k, c) * sin(a) + k * dot(k, c) * (1.0 - ca);
}
