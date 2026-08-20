const FNV1A64_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV1A64_PRIME: u64 = 0x0000_0100_0000_01b3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StableFnv1a64(u64);

impl StableFnv1a64 {
    pub const fn new() -> Self {
        Self(FNV1A64_OFFSET_BASIS)
    }

    pub fn update(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(FNV1A64_PRIME);
        }
    }

    pub const fn finish(self) -> u64 {
        self.0
    }

    pub fn finish_hex(self) -> String {
        format!("{:016x}", self.finish())
    }
}

impl Default for StableFnv1a64 {
    fn default() -> Self {
        Self::new()
    }
}

pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = StableFnv1a64::new();
    hash.update(bytes);
    hash.finish()
}

pub fn fnv1a64_hex(bytes: &[u8]) -> String {
    let mut hash = StableFnv1a64::new();
    hash.update(bytes);
    hash.finish_hex()
}
