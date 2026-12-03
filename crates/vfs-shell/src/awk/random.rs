//! Run-local MT19937 implements PHP's seeded mt_rand stream without shared
//! process state. It is for awk calculations, with no security guarantees.

const SIZE: usize = 624;

pub(super) struct Generator {
    words: [u32; SIZE],
    cursor: usize,
}

impl Generator {
    pub(super) fn new(seed: u32) -> Self {
        let mut words = [0; SIZE];
        words[0] = seed;
        for i in 1..SIZE {
            words[i] = 1_812_433_253_u32
                .wrapping_mul(words[i - 1] ^ (words[i - 1] >> 30))
                .wrapping_add(i as u32);
        }
        Self {
            words,
            cursor: SIZE,
        }
    }

    /// Twist one block then temper the next word. PHP exposes 31 bits.
    pub(super) fn next(&mut self) -> f64 {
        if self.cursor == SIZE {
            for i in 0..SIZE {
                let joined =
                    (self.words[i] & 0x8000_0000) | (self.words[(i + 1) % SIZE] & 0x7fff_ffff);
                let odd = if joined & 1 == 1 { 0x9908_b0df } else { 0 };
                self.words[i] = self.words[(i + 397) % SIZE] ^ (joined >> 1) ^ odd;
            }
            self.cursor = 0;
        }
        let mut value = self.words[self.cursor];
        self.cursor += 1;
        value ^= value >> 11;
        value ^= (value << 7) & 0x9d2c_5680;
        value ^= (value << 15) & 0xefc6_0000;
        value ^= value >> 18;
        f64::from(value >> 1) / f64::from(i32::MAX)
    }
}

pub(super) fn clock_seed() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as u32
}
