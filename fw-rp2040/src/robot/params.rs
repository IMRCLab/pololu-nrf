pub struct Params {
    pub wheel_radius: f32,   // m
    pub wheel_base: f32,     // m
    pub counts_per_rev: f32, // encoder counts per wheel revolution
}

pub const POLOLU_3PI: Params = Params {
    wheel_radius: 0.016,
    wheel_base: 0.0842,
    counts_per_rev: 183.0, // 12 counts per motor revolution × 15.25 gearbox
};
