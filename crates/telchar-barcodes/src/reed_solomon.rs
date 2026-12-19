//! Error correction codes of Reed and Solomon over the field with 256
//! elements.

pub(crate) struct Field {
    powers: [u8; 255],
    logarithms: [u8; 256],
}

impl Field {
    /// The field of a polynomial of degree 8, with 2 as its generator.
    pub(crate) fn new(polynomial: u16) -> Self {
        let (mut powers, mut logarithms) = ([0; 255], [0; 256]);
        let mut value = 1u16;
        for (exponent, power) in powers.iter_mut().enumerate() {
            *power = value as u8;
            logarithms[usize::from(value)] = exponent as u8;
            value <<= 1;
            if value > 255 {
                value ^= polynomial;
            }
        }
        Self { powers, logarithms }
    }

    fn multiply(&self, a: u8, b: u8) -> u8 {
        if a == 0 || b == 0 {
            return 0;
        }
        let sum = usize::from(self.logarithms[usize::from(a)]) + usize::from(self.logarithms[usize::from(b)]);
        self.powers[sum % 255]
    }

    /// The generator polynomial with `count` roots, without its first
    /// coefficient. The first root is 2 to the power of `first`.
    pub(crate) fn generator(&self, count: usize, first: usize) -> Vec<u8> {
        let mut out = vec![0; count];
        if let Some(last) = out.last_mut() {
            *last = 1;
        }
        for root in (first..first + count).map(|e| self.powers[e % 255]) {
            for i in 0..count {
                out[i] = self.multiply(out[i], root) ^ out.get(i + 1).copied().unwrap_or(0);
            }
        }
        out
    }

    /// The codewords that make the data divisible by the generator.
    pub(crate) fn correction(&self, data: impl IntoIterator<Item = u8>, generator: &[u8]) -> Vec<u8> {
        let mut rest = vec![0; generator.len()];
        for byte in data {
            let factor = byte ^ rest.first().copied().unwrap_or(0);
            rest.rotate_left(1);
            if let Some(last) = rest.last_mut() {
                *last = 0;
            }
            for (r, &g) in rest.iter_mut().zip(generator) {
                *r ^= self.multiply(g, factor);
            }
        }
        rest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_codewords() {
        // "123456" as Data Matrix, the example of its standard.
        let field = Field::new(0x12D);
        assert_eq!(field.correction([142, 164, 186], &field.generator(5, 1)), [114, 25, 5, 88, 102]);
        // "01234567" as QR code 1-M, the example of its standard.
        let data = [16, 32, 12, 86, 97, 128, 236, 17, 236, 17, 236, 17, 236, 17, 236, 17];
        let field = Field::new(0x11D);
        let expected = [165, 36, 212, 193, 237, 54, 199, 135, 44, 85];
        assert_eq!(field.correction(data, &field.generator(10, 0)), expected);
    }
}
