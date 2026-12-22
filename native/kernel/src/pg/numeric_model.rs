use super::numeric::{Sign, MAX_OUTPUT_BYTES};

#[derive(Debug, Clone)]
pub struct ModelNumeric {
    pub sign: Sign,
    pub weight: i16,
    pub dscale: u16,
    pub digits: Vec<u16>,
}

impl ModelNumeric {
    pub fn encode(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(8 + self.digits.len() * 2);
        v.extend((self.digits.len() as i16).to_be_bytes());
        v.extend(self.weight.to_be_bytes());
        let raw = match self.sign {
            Sign::Pos => 0x0000u16,
            Sign::Neg => 0x4000,
            Sign::NaN => 0xC000,
            Sign::Infinity => 0xD000,
            Sign::NegInfinity => 0xF000,
        };
        v.extend(raw.to_be_bytes());
        v.extend((self.dscale as i16).to_be_bytes());
        for d in &self.digits {
            v.extend(d.to_be_bytes());
        }
        v
    }

    pub fn format_model(&self) -> Result<String, &'static str> {
        match self.sign {
            Sign::NaN => return Ok("NaN".into()),
            Sign::Infinity => return Ok("Infinity".into()),
            Sign::NegInfinity => return Ok("-Infinity".into()),
            _ => {}
        }
        let groups: Vec<String> = self.digits.iter().map(|d| format!("{d:04}")).collect();
        let int_groups = if self.weight < 0 { 0 } else { self.weight as usize + 1 };
        let mut int_part = String::new();
        if self.weight < 0 || self.digits.is_empty() {
            int_part.push('0');
        } else {
            for g in 0..int_groups {
                let raw = groups.get(g).cloned().unwrap_or_else(|| "0000".into());
                if g == 0 {
                    let trimmed = raw.trim_start_matches('0');
                    int_part.push_str(if trimmed.is_empty() { "0" } else { trimmed });
                } else {
                    int_part.push_str(&raw);
                }
            }
        }
        let mut frac = String::new();
        let mut g = self.weight as i32 + 1;
        while frac.len() < self.dscale as usize {
            let raw = if g >= 0 && (g as usize) < groups.len() {
                groups[g as usize].clone()
            } else {
                "0000".into()
            };
            frac.push_str(&raw);
            g += 1;
        }
        frac.truncate(self.dscale as usize);
        let mut body = int_part;
        if self.dscale > 0 {
            body.push('.');
            body.push_str(&frac);
        }
        let negative = self.sign == Sign::Neg
            && body.chars().any(|c| c != '0' && c != '.');
        let mut out = String::new();
        if negative {
            out.push('-');
        }
        out.push_str(&body);
        if out.len() > MAX_OUTPUT_BYTES {
            return Err("too large");
        }
        Ok(out)
    }
}

pub fn valid_canonical(m: &ModelNumeric) -> bool {
    if m.digits.len() > i16::MAX as usize || m.dscale > i16::MAX as u16 {
        return false;
    }
    if m.digits.is_empty() {
        return m.sign == Sign::Pos && m.weight == 0;
    }
    if let Some(&first) = m.digits.first() {
        if first == 0 || first > 9999 {
            return false;
        }
    }
    m.digits.iter().enumerate().all(|(i, &d)| {
        if d > 9999 {
            return false;
        }
        let p = m.weight as i32 - i as i32;
        if p >= 0 {
            return true;
        }
        let group = (-p) as usize;
        let start = (group - 1) * 4;
        let shown = (m.dscale as usize).saturating_sub(start).min(4);
        let hidden = 4 - shown;
        (d as u32) % 10u32.pow(hidden as u32) == 0
    })
}
