//! Big-endian bit reader. Every read past the end returns None.

pub struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Bits<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Bits { data, pos: 0 }
    }

    /// The next `n` (at most 24) bits without consuming them, zero-padded past the end.
    pub fn peek(&self, n: usize) -> u32 {
        let byte = self.pos / 8;
        let mut word = [0u8; 4];
        if byte < self.data.len() {
            let available = (self.data.len() - byte).min(4);
            word[..available].copy_from_slice(&self.data[byte..byte + available]);
        }
        if n == 0 {
            return 0;
        }
        (u32::from_be_bytes(word) << (self.pos % 8)) >> (32 - n)
    }

    pub fn skip(&mut self, n: usize) -> Option<()> {
        self.pos += n;
        (self.pos <= self.data.len() * 8).then_some(())
    }

    pub fn read(&mut self, n: usize) -> Option<u32> {
        let value = self.peek(n);
        self.skip(n)?;
        Some(value)
    }

    pub fn flag(&mut self) -> Option<bool> {
        Some(self.read(1)? == 1)
    }

    pub fn align(&mut self) {
        self.pos = self.pos.div_ceil(8) * 8;
    }

    pub fn bytes_read(&self) -> usize {
        self.pos.div_ceil(8)
    }

    /// Unsigned Exp-Golomb code, as used in H.264 headers.
    pub fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while !self.flag()? {
            zeros += 1;
            if zeros > 20 {
                return None;
            }
        }
        Some((1 << zeros) - 1 + self.read(zeros)?)
    }

    pub fn se(&mut self) -> Option<i32> {
        let k = self.ue()? as i32;
        Some(if k % 2 == 0 { -(k / 2) } else { (k + 1) / 2 })
    }
}
