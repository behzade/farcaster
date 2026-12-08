/// Pure-Rust ISO/IEC 18004 QR Code encoder (Byte mode, Error Correction Level L,
/// Versions 1–9, up to 230 payload bytes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QrMatrix {
    size: usize,
    modules: Vec<bool>,
}

struct VersionSpec {
    version: usize,
    size: usize,
    data_codewords: usize,
    ec_per_block: usize,
    blocks: usize,
    alignment: &'static [usize],
}

const VERSION_SPECS: &[VersionSpec] = &[
    VersionSpec {
        version: 1,
        size: 21,
        data_codewords: 19,
        ec_per_block: 7,
        blocks: 1,
        alignment: &[],
    },
    VersionSpec {
        version: 2,
        size: 25,
        data_codewords: 34,
        ec_per_block: 10,
        blocks: 1,
        alignment: &[6, 18],
    },
    VersionSpec {
        version: 3,
        size: 29,
        data_codewords: 55,
        ec_per_block: 15,
        blocks: 1,
        alignment: &[6, 22],
    },
    VersionSpec {
        version: 4,
        size: 33,
        data_codewords: 80,
        ec_per_block: 20,
        blocks: 1,
        alignment: &[6, 26],
    },
    VersionSpec {
        version: 5,
        size: 37,
        data_codewords: 108,
        ec_per_block: 26,
        blocks: 1,
        alignment: &[6, 30],
    },
    VersionSpec {
        version: 6,
        size: 41,
        data_codewords: 136,
        ec_per_block: 18,
        blocks: 2,
        alignment: &[6, 34],
    },
    VersionSpec {
        version: 7,
        size: 45,
        data_codewords: 156,
        ec_per_block: 20,
        blocks: 2,
        alignment: &[6, 22, 38],
    },
    VersionSpec {
        version: 8,
        size: 49,
        data_codewords: 194,
        ec_per_block: 24,
        blocks: 2,
        alignment: &[6, 24, 42],
    },
    VersionSpec {
        version: 9,
        size: 53,
        data_codewords: 232,
        ec_per_block: 30,
        blocks: 2,
        alignment: &[6, 26, 46],
    },
];

impl QrMatrix {
    pub fn encode(data: &[u8]) -> Option<Self> {
        // Byte mode header is 4-bit mode + 8-bit length + data bytes + 4-bit terminator.
        let required_bytes = data.len().checked_add(2)?;
        let spec = VERSION_SPECS
            .iter()
            .find(|spec| required_bytes <= spec.data_codewords)?;

        let mut bits = Vec::with_capacity(spec.data_codewords * 8);
        push_bits(&mut bits, 0b0100, 4); // Byte mode indicator
        push_bits(&mut bits, data.len() as u32, 8);
        for &byte in data {
            push_bits(&mut bits, u32::from(byte), 8);
        }
        let max_bits = spec.data_codewords * 8;
        let terminator = (max_bits - bits.len()).min(4);
        push_bits(&mut bits, 0, terminator);
        while !bits.len().is_multiple_of(8) {
            bits.push(false);
        }
        let mut codewords = Vec::with_capacity(spec.data_codewords);
        for chunk in bits.as_chunks::<8>().0 {
            let mut byte = 0u8;
            for &bit in chunk {
                byte = (byte << 1) | u8::from(bit);
            }
            codewords.push(byte);
        }
        let pad_bytes = [0xec_u8, 0x11_u8];
        let mut pad_index = 0usize;
        while codewords.len() < spec.data_codewords {
            codewords.push(pad_bytes[pad_index % 2]);
            pad_index += 1;
        }

        // Split into equal blocks (all V1–V9 Level L blocks are uniform) and interleave.
        let block_len = spec.data_codewords / spec.blocks;
        let mut data_blocks = Vec::with_capacity(spec.blocks);
        let mut ec_blocks = Vec::with_capacity(spec.blocks);
        for block in 0..spec.blocks {
            let slice = &codewords[block * block_len..(block + 1) * block_len];
            data_blocks.push(slice.to_vec());
            ec_blocks.push(reed_solomon(slice, spec.ec_per_block));
        }

        let mut stream = Vec::with_capacity(spec.data_codewords + spec.blocks * spec.ec_per_block);
        for i in 0..block_len {
            for block in &data_blocks {
                stream.push(block[i]);
            }
        }
        for i in 0..spec.ec_per_block {
            for block in &ec_blocks {
                stream.push(block[i]);
            }
        }

        let size = spec.size;
        let mut modules = vec![false; size * size];
        let mut reserved = vec![false; size * size];

        place_finder(&mut modules, &mut reserved, size, 0, 0);
        place_finder(&mut modules, &mut reserved, size, 0, size - 7);
        place_finder(&mut modules, &mut reserved, size, size - 7, 0);

        for &r in spec.alignment {
            for &c in spec.alignment {
                let overlaps_finder =
                    (r <= 8 && c <= 8) || (r <= 8 && c >= size - 9) || (r >= size - 9 && c <= 8);
                if !overlaps_finder {
                    place_alignment(&mut modules, &mut reserved, size, r, c);
                }
            }
        }

        // Timing patterns
        for i in 8..size - 8 {
            let dark = i % 2 == 0;
            set_function(&mut modules, &mut reserved, size, 6, i, dark);
            set_function(&mut modules, &mut reserved, size, i, 6, dark);
        }

        // Dark module
        set_function(
            &mut modules,
            &mut reserved,
            size,
            4 * spec.version + 9,
            8,
            true,
        );

        // Reserve format info strips
        for i in 0..9 {
            if i != 6 {
                reserved[8 * size + i] = true;
                reserved[i * size + 8] = true;
            }
        }
        for i in 0..8 {
            reserved[8 * size + (size - 1 - i)] = true;
            reserved[(size - 1 - i) * size + 8] = true;
        }

        // Version information blocks (ISO/IEC 18004 Section 7.10, required for V7+)
        if spec.version >= 7 {
            write_version_info(&mut modules, &mut reserved, size, spec.version);
        }

        // Place data bits in upward/downward zigzag columns
        let mut bit_index = 0usize;
        let total_bits = stream.len() * 8;
        let mut upward = true;
        let mut col = (size - 1) as isize;
        while col > 0 {
            if col == 6 {
                col -= 1;
            }
            for step in 0..size {
                let row = if upward { size - 1 - step } else { step };
                for dx in 0..2 {
                    let c = (col - dx) as usize;
                    if reserved[row * size + c] {
                        continue;
                    }
                    let bit = if bit_index < total_bits {
                        let byte = stream[bit_index / 8];
                        let shift = 7 - (bit_index % 8);
                        bit_index += 1;
                        ((byte >> shift) & 1) != 0
                    } else {
                        false
                    };
                    modules[row * size + c] = bit;
                }
            }
            upward = !upward;
            col -= 2;
        }

        // Evaluate all 8 standard masks and pick lowest penalty
        let mut best_modules = modules.clone();
        let mut best_penalty = usize::MAX;
        for mask in 0..8u8 {
            let mut candidate = modules.clone();
            for row in 0..size {
                for col in 0..size {
                    if !reserved[row * size + col] && mask_condition(mask, row, col) {
                        candidate[row * size + col] = !candidate[row * size + col];
                    }
                }
            }
            write_format_info(&mut candidate, size, mask);
            let penalty = penalty_score(&candidate, size);
            if penalty < best_penalty {
                best_penalty = penalty;
                best_modules = candidate;
            }
        }

        Some(Self {
            size,
            modules: best_modules,
        })
    }

    pub fn size(&self) -> usize {
        self.size
    }

    pub fn get(&self, row: usize, col: usize) -> bool {
        self.modules
            .get(row * self.size + col)
            .copied()
            .unwrap_or(false)
    }
}

fn push_bits(out: &mut Vec<bool>, value: u32, count: usize) {
    for shift in (0..count).rev() {
        out.push(((value >> shift) & 1) != 0);
    }
}

fn set_function(
    modules: &mut [bool],
    reserved: &mut [bool],
    size: usize,
    row: usize,
    col: usize,
    dark: bool,
) {
    if row < size && col < size {
        modules[row * size + col] = dark;
        reserved[row * size + col] = true;
    }
}

fn place_finder(modules: &mut [bool], reserved: &mut [bool], size: usize, top: usize, left: usize) {
    for dr in -1..=7isize {
        for dc in -1..=7isize {
            let r = top as isize + dr;
            let c = left as isize + dc;
            if r < 0 || c < 0 || r >= size as isize || c >= size as isize {
                continue;
            }
            let in_box = (0..7).contains(&dr) && (0..7).contains(&dc);
            let dark = in_box
                && (dr == 0
                    || dr == 6
                    || dc == 0
                    || dc == 6
                    || ((2..=4).contains(&dr) && (2..=4).contains(&dc)));
            set_function(modules, reserved, size, r as usize, c as usize, dark);
        }
    }
}

fn place_alignment(
    modules: &mut [bool],
    reserved: &mut [bool],
    size: usize,
    center_r: usize,
    center_c: usize,
) {
    for dr in -2..=2isize {
        for dc in -2..=2isize {
            let dark = dr.abs().max(dc.abs()) != 1;
            set_function(
                modules,
                reserved,
                size,
                (center_r as isize + dr) as usize,
                (center_c as isize + dc) as usize,
                dark,
            );
        }
    }
}

fn mask_condition(mask: u8, row: usize, col: usize) -> bool {
    match mask {
        0 => (row + col).is_multiple_of(2),
        1 => row.is_multiple_of(2),
        2 => col.is_multiple_of(3),
        3 => (row + col).is_multiple_of(3),
        4 => ((row / 2) + (col / 3)).is_multiple_of(2),
        5 => ((row * col) % 2) + ((row * col) % 3) == 0,
        6 => (((row * col) % 2) + ((row * col) % 3)).is_multiple_of(2),
        _ => (((row + col) % 2) + ((row * col) % 3)).is_multiple_of(2),
    }
}

fn write_format_info(modules: &mut [bool], size: usize, mask: u8) {
    // EC level L = 0b01
    let data = (0b01_u32 << 3) | u32::from(mask & 0b111);
    let mut rem = data << 10;
    let generator = 0b101_0011_0111_u32;
    for shift in (10..=14).rev() {
        if (rem >> shift) & 1 != 0 {
            rem ^= generator << (shift - 10);
        }
    }
    let bits = ((data << 10) | rem) ^ 0b101_0100_0001_0010;
    let bit = |i: usize| ((bits >> i) & 1) != 0;

    // Around top-left finder
    let coords_a = [
        (8, 0),
        (8, 1),
        (8, 2),
        (8, 3),
        (8, 4),
        (8, 5),
        (8, 7),
        (8, 8),
        (7, 8),
        (5, 8),
        (4, 8),
        (3, 8),
        (2, 8),
        (1, 8),
        (0, 8),
    ];
    for (i, &(r, c)) in coords_a.iter().enumerate() {
        modules[r * size + c] = bit(14 - i);
    }

    // Split between bottom-left (bits 14..=8) and top-right (bits 7..=0) finders
    for i in 0..7 {
        modules[(size - 1 - i) * size + 8] = bit(14 - i);
    }
    for i in 0..8 {
        modules[8 * size + (size - 8 + i)] = bit(7 - i);
    }
}

fn write_version_info(modules: &mut [bool], reserved: &mut [bool], size: usize, version: usize) {
    let bits = version_info_bits(version);
    for i in 0..18 {
        let dark = ((bits >> i) & 1) != 0;
        let major = i / 3;
        let minor = size - 11 + (i % 3);
        // Bottom-left 3x6 block
        set_function(modules, reserved, size, minor, major, dark);
        // Top-right 6x3 block
        set_function(modules, reserved, size, major, minor, dark);
    }
}

fn version_info_bits(version: usize) -> u32 {
    let data = (version as u32) & 0x3f;
    let mut rem = data << 12;
    let generator = 0x1f25_u32;
    for shift in (12..=17).rev() {
        if (rem >> shift) & 1 != 0 {
            rem ^= generator << (shift - 12);
        }
    }
    (data << 12) | rem
}

fn penalty_score(modules: &[bool], size: usize) -> usize {
    let mut score = 0usize;
    for r in 0..size {
        let mut run = 1usize;
        for c in 1..size {
            if modules[r * size + c] == modules[r * size + c - 1] {
                run += 1;
            } else {
                if run >= 5 {
                    score += run - 2;
                }
                run = 1;
            }
        }
        if run >= 5 {
            score += run - 2;
        }
    }
    for c in 0..size {
        let mut run = 1usize;
        for r in 1..size {
            if modules[r * size + c] == modules[(r - 1) * size + c] {
                run += 1;
            } else {
                if run >= 5 {
                    score += run - 2;
                }
                run = 1;
            }
        }
        if run >= 5 {
            score += run - 2;
        }
    }
    for r in 0..size - 1 {
        for c in 0..size - 1 {
            let v = modules[r * size + c];
            if v == modules[r * size + c + 1]
                && v == modules[(r + 1) * size + c]
                && v == modules[(r + 1) * size + c + 1]
            {
                score += 3;
            }
        }
    }
    score
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut result = 0u8;
    for _ in 0..8 {
        if b & 1 != 0 {
            result ^= a;
        }
        let carry = a & 0x80;
        a <<= 1;
        if carry != 0 {
            a ^= 0x1d;
        }
        b >>= 1;
    }
    result
}

fn reed_solomon(data: &[u8], ec_len: usize) -> Vec<u8> {
    let mut generator = vec![0u8; ec_len];
    if let Some(last) = generator.last_mut() {
        *last = 1;
    }
    let mut root = 1u8;
    for _ in 0..ec_len {
        for i in 0..ec_len {
            generator[i] = gf_mul(generator[i], root);
            if i + 1 < ec_len {
                generator[i] ^= generator[i + 1];
            }
        }
        root = gf_mul(root, 2);
    }

    let mut remainder = vec![0u8; ec_len];
    for &byte in data {
        let factor = byte ^ remainder[0];
        remainder.rotate_left(1);
        if let Some(last) = remainder.last_mut() {
            *last = 0;
        }
        for (slot, &coeff) in remainder.iter_mut().zip(&generator) {
            *slot ^= gf_mul(coeff, factor);
        }
    }
    remainder
}

#[cfg(test)]
#[path = "qr_tests.rs"]
mod tests;
