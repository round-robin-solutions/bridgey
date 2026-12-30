//! The one thing read from a shared screen's H.264 before a decoder gets it: how large its pictures are. The announced
//! size is only a word next to the video. A decoder allocates what the video's own sequence parameter set (SPS) says, up
//! to 16 pictures of it, before any cropping, so that size is what counts here.

/// A picture this large is always taken: a folding phone that opens grows without a word when it cannot be controlled.
const ALWAYS: u32 = 1_920;
/// What encoders add to a side to round it up.
const PADDING: u32 = 64;

/// Whether every picture `access_unit` (Annex B) can start is within the announced one, whichever way round it is held.
/// An SPS that cannot be read is not.
pub(crate) fn fits(access_unit: &[u8], announced: &[u32]) -> bool {
    let most = announced.iter().copied().fold(ALWAYS, u32::max) + PADDING;
    sps(access_unit).all(|unit| coded_size(unit).is_some_and(|(width, height)| width <= most && height <= most))
}

/// The SPS units of an access unit, from the byte after their header up to the end of the data.
fn sps(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    data.windows(4).enumerate().filter(|(_, w)| w[..3] == [0, 0, 1] && w[3] & 0x1F == 7).map(|(at, _)| &data[at + 4..])
}

/// The picture size in an SPS (ITU-T H.264, 7.3.2.1.1), in whole macroblocks and before cropping.
fn coded_size(unit: &[u8]) -> Option<(u32, u32)> {
    let mut bits = Bits::new(unit);
    let profile = bits.take(8)?;
    bits.take(16)?;
    bits.ue()?;
    if [100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135].contains(&profile) {
        let chroma = bits.ue()?;
        if chroma == 3 {
            bits.take(1)?;
        }
        bits.ue()?;
        bits.ue()?;
        bits.take(1)?;
        if bits.take(1)? == 1 {
            for list in 0..if chroma == 3 { 12 } else { 8 } {
                if bits.take(1)? == 1 {
                    bits.scaling_list(if list < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    bits.ue()?;
    match bits.ue()? {
        0 => {
            bits.ue()?;
        }
        1 => {
            bits.take(1)?;
            bits.ue()?;
            bits.ue()?;
            let cycle = bits.ue()?;
            for _ in 0..(cycle <= 255).then_some(cycle)? {
                bits.ue()?;
            }
        }
        _ => {}
    }
    bits.ue()?;
    bits.take(1)?;
    let width = bits.ue()?.checked_add(1)?;
    let height = bits.ue()?.checked_add(1)?;
    let fields = 2 - bits.take(1)?;
    Some((width.checked_mul(16)?, height.checked_mul(16)?.checked_mul(fields)?))
}

/// Reads bits, leaving out the emulation prevention bytes (`00 00 03`).
struct Bits<'a> {
    rest: std::slice::Iter<'a, u8>,
    zeros: u32,
    byte: u8,
    left: u32,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Bits<'a> {
        Bits { rest: data.iter(), zeros: 0, byte: 0, left: 0 }
    }

    fn bit(&mut self) -> Option<u32> {
        if self.left == 0 {
            let mut byte = *self.rest.next()?;
            if self.zeros >= 2 && byte == 3 {
                self.zeros = 0;
                byte = *self.rest.next()?;
            }
            self.zeros = if byte == 0 { self.zeros + 1 } else { 0 };
            (self.byte, self.left) = (byte, 8);
        }
        self.left -= 1;
        Some(u32::from(self.byte >> self.left & 1))
    }

    fn take(&mut self, count: u32) -> Option<u32> {
        (0..count).try_fold(0, |value, _| Some(value << 1 | self.bit()?))
    }

    /// An Exp-Golomb number. A signed one is as long, so it is skipped the same way.
    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some((1 << zeros) - 1 + self.take(zeros)?)
    }

    fn scaling_list(&mut self, size: u32) -> Option<()> {
        let (mut last, mut next) = (8i64, 8i64);
        for _ in 0..size {
            if next != 0 {
                let code = i64::from(self.ue()?);
                let delta = if code % 2 == 1 { (code + 1) / 2 } else { -code / 2 };
                next = (last + delta).rem_euclid(256);
            }
            if next != 0 {
                last = next;
            }
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A baseline SPS for a picture of `width` by `height` macroblocks, as a stream starts with it.
    fn stream(width: u32, height: u32) -> Vec<u8> {
        let mut bits = String::from("010000100000000000011110");
        for n in [0, 0, 2, 1] {
            bits += &ue(n);
        }
        bits += "0";
        bits += &(ue(width - 1) + &ue(height - 1) + "1100" + "1");
        while bits.len() % 8 != 0 {
            bits.push('0');
        }
        let mut out = vec![0, 0, 0, 1, 0x67];
        let mut zeros = 0;
        for at in (0..bits.len()).step_by(8) {
            let byte = u8::from_str_radix(&bits[at..at + 8], 2).unwrap();
            if zeros >= 2 && byte <= 3 {
                out.push(3);
                zeros = 0;
            }
            zeros = if byte == 0 { zeros + 1 } else { 0 };
            out.push(byte);
        }
        out
    }

    fn ue(n: u32) -> String {
        let code = format!("{:b}", n + 1);
        "0".repeat(code.len() - 1) + &code
    }

    #[test]
    fn a_picture_larger_than_the_announced_one_never_reaches_a_decoder() {
        // A real encoder's (High profile) and ones made here.
        let (_, sets, first) = crate::screen::sim_frames().remove(0);
        assert!(sets);
        assert_eq!(sps(&first).map(coded_size).collect::<Vec<_>>(), [Some((96, 160))]);
        assert_eq!(coded_size(&stream(100, 45)[5..]), Some((1_600, 720)));
        assert!(fits(&first, &[96, 160]));
        assert!(fits(&stream(45, 100), &[1_600, 720]), "turned round");
        assert!(fits(&stream(256, 144), &[4_096, 2_304]));
        assert!(!fits(&stream(256, 144), &[1_600, 720]));
        assert!(!fits(&stream(1_024, 1_024), &[4_096, 4_096]), "16,384 by 16,384");
        assert!(!fits(&stream(100, 45)[..9], &[1_600, 720]), "cut short");
        let mut second = stream(100, 45);
        second.extend(stream(1_024, 1_024));
        assert!(!fits(&second, &[1_600, 720]), "every one counts");
        assert!(fits(&[0, 0, 0, 1, 0x41, 0x9A], &[1_600, 720]), "a frame without one goes on");
    }
}
