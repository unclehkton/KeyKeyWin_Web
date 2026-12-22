//! Pure-Rust Mandarin Bopomofo phonology, 79x79 absolute-order key codec,
//! all 5 Bopomofo/Pinyin keyboard layouts (Standard, ETen, Hsu, ETen26, Hanyu Pinyin),
//! and reading buffer automaton.
//!
//! Bit layout and 2-byte `absolute_order_string` encoding are binary-compatible
//! with existing `SmartMandarinUserData.db` and `MJSR version 1.0.0` backups.

pub const CONSONANT_MASK: u16 = 0x001f;
pub const MIDDLE_VOWEL_MASK: u16 = 0x0060;
pub const VOWEL_MASK: u16 = 0x0780;
pub const TONE_MARKER_MASK: u16 = 0x3800;

pub const B: u16 = 0x0001;
pub const P: u16 = 0x0002;
pub const M: u16 = 0x0003;
pub const F: u16 = 0x0004;
pub const D: u16 = 0x0005;
pub const T: u16 = 0x0006;
pub const N: u16 = 0x0007;
pub const L: u16 = 0x0008;
pub const G: u16 = 0x0009;
pub const K: u16 = 0x000a;
pub const H: u16 = 0x000b;
pub const J: u16 = 0x000c;
pub const Q: u16 = 0x000d;
pub const X: u16 = 0x000e;
pub const ZH: u16 = 0x000f;
pub const CH: u16 = 0x0010;
pub const SH: u16 = 0x0011;
pub const R: u16 = 0x0012;
pub const Z: u16 = 0x0013;
pub const C: u16 = 0x0014;
pub const S: u16 = 0x0015;

pub const I: u16 = 0x0020;
pub const U: u16 = 0x0040;
pub const UE: u16 = 0x0060;

pub const A: u16 = 0x0080;
pub const O: u16 = 0x0100;
pub const ER: u16 = 0x0180;
pub const E: u16 = 0x0200;
pub const AI: u16 = 0x0280;
pub const EI: u16 = 0x0300;
pub const AO: u16 = 0x0380;
pub const OU: u16 = 0x0400;
pub const AN: u16 = 0x0480;
pub const EN: u16 = 0x0500;
pub const ANG: u16 = 0x0580;
pub const ENG: u16 = 0x0600;
pub const ERR: u16 = 0x0680;

pub const TONE1: u16 = 0x0000;
pub const TONE2: u16 = 0x0800;
pub const TONE3: u16 = 0x1000;
pub const TONE4: u16 = 0x1800;
pub const TONE5: u16 = 0x2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct BopomofoSyllable(pub u16);

impl BopomofoSyllable {
    pub const fn new(bits: u16) -> Self {
        Self(bits)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn has_consonant(self) -> bool {
        (self.0 & CONSONANT_MASK) != 0
    }

    pub const fn has_middle_vowel(self) -> bool {
        (self.0 & MIDDLE_VOWEL_MASK) != 0
    }

    pub const fn has_vowel(self) -> bool {
        (self.0 & VOWEL_MASK) != 0
    }

    pub const fn has_tone_marker(self) -> bool {
        (self.0 & TONE_MARKER_MASK) != 0
    }

    pub const fn consonant(self) -> u16 {
        self.0 & CONSONANT_MASK
    }

    pub const fn middle_vowel(self) -> u16 {
        self.0 & MIDDLE_VOWEL_MASK
    }

    pub const fn vowel(self) -> u16 {
        self.0 & VOWEL_MASK
    }

    pub const fn tone_marker(self) -> u16 {
        self.0 & TONE_MARKER_MASK
    }

    pub const fn belongs_to_jqx_class(self) -> bool {
        matches!(self.consonant(), J | Q | X)
    }

    pub const fn belongs_to_zcsr_class(self) -> bool {
        let c = self.consonant();
        c >= ZH && c <= S
    }

    pub const fn mask_type(self) -> u16 {
        let mut m = 0u16;
        if self.has_consonant() {
            m |= CONSONANT_MASK;
        }
        if self.has_middle_vowel() {
            m |= MIDDLE_VOWEL_MASK;
        }
        if self.has_vowel() {
            m |= VOWEL_MASK;
        }
        if self.has_tone_marker() {
            m |= TONE_MARKER_MASK;
        }
        m
    }

    pub const fn combine(self, other: Self) -> Self {
        let mut s = self.0;
        if (other.0 & CONSONANT_MASK) != 0 {
            s = (s & !CONSONANT_MASK) | (other.0 & CONSONANT_MASK);
        }
        if (other.0 & MIDDLE_VOWEL_MASK) != 0 {
            s = (s & !MIDDLE_VOWEL_MASK) | (other.0 & MIDDLE_VOWEL_MASK);
        }
        if (other.0 & VOWEL_MASK) != 0 {
            s = (s & !VOWEL_MASK) | (other.0 & VOWEL_MASK);
        }
        if (other.0 & TONE_MARKER_MASK) != 0 {
            s = (s & !TONE_MARKER_MASK) | (other.0 & TONE_MARKER_MASK);
        }
        Self(s)
    }

    pub const fn absolute_order(self) -> i16 {
        let c = (self.0 & CONSONANT_MASK) as i16;
        let mv = ((self.0 & MIDDLE_VOWEL_MASK) >> 5) as i16;
        let v = ((self.0 & VOWEL_MASK) >> 7) as i16;
        let t = ((self.0 & TONE_MARKER_MASK) >> 11) as i16;
        c + mv * 22 + v * 22 * 4 + t * 22 * 4 * 14
    }

    pub fn absolute_order_string(self) -> String {
        let order = self.absolute_order();
        let low = (48 + (order % 79)) as u8 as char;
        let high = (48 + (order / 79)) as u8 as char;
        let mut s = String::with_capacity(2);
        s.push(low);
        s.push(high);
        s
    }

    pub const fn from_absolute_order(order: i16) -> Self {
        if order < 0 {
            return Self(0);
        }
        let o = order as u16;
        let bits = (o % 22)
            | (((o / 22) % 4) << 5)
            | (((o / (22 * 4)) % 14) << 7)
            | (((o / (22 * 4 * 14)) % 5) << 11);
        Self(bits)
    }

    pub fn from_absolute_order_string(s: &str) -> Self {
        let b = s.as_bytes();
        if b.len() != 2 {
            return Self(0);
        }
        let low = (b[0] as i16) - 48;
        let high = (b[1] as i16) - 48;
        if !(0..79).contains(&low) || !(0..79).contains(&high) {
            return Self(0);
        }
        Self::from_absolute_order(high * 79 + low)
    }

    pub fn from_composed_string(s: &str) -> Self {
        let mut syl = Self(0);
        for ch in s.chars() {
            if let Some(comp) = char_to_component(ch) {
                syl = syl.combine(Self(comp));
            }
        }
        syl
    }

    pub fn composed_string(self) -> String {
        let mut out = String::with_capacity(12);
        if let Some(c) = component_to_char(self.consonant()) {
            out.push(c);
        }
        if let Some(c) = component_to_char(self.middle_vowel()) {
            out.push(c);
        }
        if let Some(c) = component_to_char(self.vowel()) {
            out.push(c);
        }
        if let Some(c) = component_to_char(self.tone_marker()) {
            out.push(c);
        }
        out
    }

    pub fn from_hanyu_pinyin(input: &str) -> Self {
        if input.is_empty() {
            return Self(0);
        }
        let lower = input.to_ascii_lowercase();
        let mut rest = lower.as_str();

        let mut first = 0u16;
        let mut second = 0u16;
        let mut third = 0u16;
        let mut tone = 0u16;
        let mut independent_consonant = false;

        if let Some(r) = rest.strip_prefix("yuan") {
            second = UE;
            third = AN;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("ying") {
            second = I;
            third = ENG;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("yung").or_else(|| rest.strip_prefix("yong")) {
            second = UE;
            third = ENG;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("yue") {
            second = UE;
            third = E;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("yun") {
            second = UE;
            third = EN;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("you") {
            second = I;
            third = OU;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("yu") {
            second = UE;
            rest = r;
        }

        if let Some(ch) = rest.chars().next() {
            match ch {
                'b' => { first = B; rest = &rest[1..]; }
                'p' => { first = P; rest = &rest[1..]; }
                'm' => { first = M; rest = &rest[1..]; }
                'f' => { first = F; rest = &rest[1..]; }
                'd' => { first = D; rest = &rest[1..]; }
                't' => { first = T; rest = &rest[1..]; }
                'n' => { first = N; rest = &rest[1..]; }
                'l' => { first = L; rest = &rest[1..]; }
                'g' => { first = G; rest = &rest[1..]; }
                'k' => { first = K; rest = &rest[1..]; }
                'h' => { first = H; rest = &rest[1..]; }
                'j' => { first = J; rest = &rest[1..]; }
                'q' => { first = Q; rest = &rest[1..]; }
                'x' => { first = X; rest = &rest[1..]; }
                'w' => { second = U; rest = &rest[1..]; }
                'y' => {
                    if second == 0 && third == 0 {
                        second = I;
                    }
                    rest = &rest[1..];
                }
                _ => {}
            }
        }

        if let Some(r) = rest.strip_prefix("zh") {
            first = ZH;
            independent_consonant = true;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("ch") {
            first = CH;
            independent_consonant = true;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("sh") {
            first = SH;
            independent_consonant = true;
            rest = r;
        } else if let Some(r) = rest.strip_prefix('r') {
            first = R;
            independent_consonant = true;
            rest = r;
        } else if let Some(r) = rest.strip_prefix('z') {
            first = Z;
            independent_consonant = true;
            rest = r;
        } else if let Some(r) = rest.strip_prefix('c') {
            first = C;
            independent_consonant = true;
            rest = r;
        } else if let Some(r) = rest.strip_prefix('s') {
            first = S;
            independent_consonant = true;
            rest = r;
        }

        if let Some(r) = rest.strip_prefix("veng").or_else(|| rest.strip_prefix("iong")) {
            second = UE;
            third = ENG;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("ing") {
            second = I;
            third = ENG;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("ien") {
            second = I;
            third = EN;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("iou") {
            second = I;
            third = OU;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("uen") {
            second = U;
            third = EN;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("ven") {
            second = UE;
            third = EN;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("uei") {
            second = U;
            third = EI;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("ung").or_else(|| rest.strip_prefix("ong")) {
            if first == F {
                third = ENG;
            } else {
                second = U;
                third = ENG;
            }
            rest = r;
        } else if let Some(r) = rest.strip_prefix("un") {
            second = if matches!(first, J | Q | X) { UE } else { U };
            third = EN;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("iu") {
            second = I;
            third = OU;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("in") {
            second = I;
            third = EN;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("vn") {
            second = UE;
            third = EN;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("ui") {
            second = U;
            third = EI;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("ue") {
            second = UE;
            third = E;
            rest = r;
        } else if let Some(r) = rest.strip_prefix('ü') {
            second = UE;
            rest = r;
        }

        if let Some(r) = rest.strip_prefix('i') {
            second = if independent_consonant { 0 } else { I };
            rest = r;
        } else if let Some(r) = rest.strip_prefix('u') {
            second = if matches!(first, J | Q | X) { UE } else { U };
            rest = r;
        } else if let Some(r) = rest.strip_prefix('v') {
            second = UE;
            rest = r;
        }

        if let Some(r) = rest.strip_prefix("ang") {
            third = ANG;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("eng") {
            third = ENG;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("err") {
            third = ERR;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("ai") {
            third = AI;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("ei") {
            third = EI;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("ao") {
            third = AO;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("ou") {
            third = OU;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("an") {
            third = AN;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("en") {
            third = EN;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("er") {
            third = ERR;
            rest = r;
        } else if let Some(r) = rest.strip_prefix('a') {
            third = A;
            rest = r;
        } else if let Some(r) = rest.strip_prefix('o') {
            third = O;
            rest = r;
        } else if let Some(r) = rest.strip_prefix('e') {
            third = if second != 0 { E } else { ER };
            rest = r;
        }

        if let Some(ch) = rest.chars().next() {
            tone = match ch {
                '1' => TONE1,
                '2' => TONE2,
                '3' => TONE3,
                '4' => TONE4,
                '5' => TONE5,
                _ => 0,
            };
        }

        Self(first | second | third | tone)
    }

    pub fn hanyu_pinyin_string(self, includes_tone: bool, use_v_for_umlaut: bool) -> String {
        let cc = self.consonant();
        let mvc = self.middle_vowel();
        let vc = self.vowel();
        let no_mv_or_v = mvc == 0 && vc == 0;

        let mut consonant = match cc {
            B => "b", P => "p", M => "m", F => "f", D => "d", T => "t", N => "n", L => "l",
            G => "g", K => "k", H => "h", J => "j", Q => "q", X => "x",
            ZH => "zh", CH => "ch", SH => "sh", R => "r", Z => "z", C => "c", S => "s",
            _ => "",
        };
        let mut middle = if no_mv_or_v && matches!(cc, J | Q | X | ZH | CH | SH | R | Z | C | S) {
            "i"
        } else {
            ""
        };

        match mvc {
            I => {
                if cc == 0 {
                    consonant = "y";
                }
                middle = if vc == 0 || cc != 0 { "i" } else { "" };
            }
            U => {
                if cc == 0 {
                    consonant = "w";
                }
                middle = if vc == 0 || cc != 0 { "u" } else { "" };
            }
            UE => {
                if cc == 0 {
                    consonant = "y";
                }
                if (cc == N || cc == L) && vc != E {
                    middle = if use_v_for_umlaut { "v" } else { "ü" };
                } else {
                    middle = "u";
                }
            }
            _ => {}
        }

        let mut vowel = match vc {
            A => "a", O => "o", ER | E => "e", AI => "ai", EI => "ei", AO => "ao", OU => "ou",
            AN => "an", EN => "en", ANG => "ang", ENG => "eng", ERR => "er",
            _ => "",
        };

        if (mvc == U || mvc == UE) && vc == ENG {
            middle = "";
            vowel = if matches!(cc, J | Q | X) {
                "iong"
            } else if cc == 0 && mvc == U {
                "eng"
            } else {
                "ong"
            };
        }
        if mvc != 0 && vc == EN {
            if cc != 0 {
                vowel = "n";
            } else if mvc == UE {
                vowel = "n";
            } else if mvc == U {
                vowel = "en";
            } else {
                vowel = "in";
            }
        }
        if cc != 0 && mvc == I && vc == OU {
            middle = "";
            vowel = "iu";
        }
        if mvc == I && vc == ENG {
            middle = "";
            vowel = "ing";
        }
        if cc != 0 && mvc == U && vc == EI {
            middle = "";
            vowel = "ui";
        }

        let tone = if includes_tone {
            match self.tone_marker() {
                TONE2 => "2",
                TONE3 => "3",
                TONE4 => "4",
                TONE5 => "5",
                _ => "",
            }
        } else {
            ""
        };

        let mut out = String::with_capacity(8);
        out.push_str(consonant);
        out.push_str(middle);
        out.push_str(vowel);
        out.push_str(tone);
        out
    }
}

pub const fn char_to_component(ch: char) -> Option<u16> {
    match ch {
        'ㄅ' => Some(B), 'ㄆ' => Some(P), 'ㄇ' => Some(M), 'ㄈ' => Some(F),
        'ㄉ' => Some(D), 'ㄊ' => Some(T), 'ㄋ' => Some(N), 'ㄌ' => Some(L),
        'ㄍ' => Some(G), 'ㄎ' => Some(K), 'ㄏ' => Some(H),
        'ㄐ' => Some(J), 'ㄑ' => Some(Q), 'ㄒ' => Some(X),
        'ㄓ' => Some(ZH), 'ㄔ' => Some(CH), 'ㄕ' => Some(SH), 'ㄖ' => Some(R),
        'ㄗ' => Some(Z), 'ㄘ' => Some(C), 'ㄙ' => Some(S),
        'ㄧ' => Some(I), 'ㄨ' => Some(U), 'ㄩ' => Some(UE),
        'ㄚ' => Some(A), 'ㄛ' => Some(O), 'ㄜ' => Some(ER), 'ㄝ' => Some(E),
        'ㄞ' => Some(AI), 'ㄟ' => Some(EI), 'ㄠ' => Some(AO), 'ㄡ' => Some(OU),
        'ㄢ' => Some(AN), 'ㄣ' => Some(EN), 'ㄤ' => Some(ANG), 'ㄥ' => Some(ENG),
        'ㄦ' => Some(ERR),
        'ˊ' => Some(TONE2), 'ˇ' => Some(TONE3), 'ˋ' => Some(TONE4), '˙' => Some(TONE5),
        _ => None,
    }
}

pub const fn component_to_char(comp: u16) -> Option<char> {
    match comp {
        B => Some('ㄅ'), P => Some('ㄆ'), M => Some('ㄇ'), F => Some('ㄈ'),
        D => Some('ㄉ'), T => Some('ㄊ'), N => Some('ㄋ'), L => Some('ㄌ'),
        G => Some('ㄍ'), K => Some('ㄎ'), H => Some('ㄏ'),
        J => Some('ㄐ'), Q => Some('ㄑ'), X => Some('ㄒ'),
        ZH => Some('ㄓ'), CH => Some('ㄔ'), SH => Some('ㄕ'), R => Some('ㄖ'),
        Z => Some('ㄗ'), C => Some('ㄘ'), S => Some('ㄙ'),
        I => Some('ㄧ'), U => Some('ㄨ'), UE => Some('ㄩ'),
        A => Some('ㄚ'), O => Some('ㄛ'), ER => Some('ㄜ'), E => Some('ㄝ'),
        AI => Some('ㄞ'), EI => Some('ㄟ'), AO => Some('ㄠ'), OU => Some('ㄡ'),
        AN => Some('ㄢ'), EN => Some('ㄣ'), ANG => Some('ㄤ'), ENG => Some('ㄥ'),
        ERR => Some('ㄦ'),
        TONE2 => Some('ˊ'), TONE3 => Some('ˇ'), TONE4 => Some('ˋ'), TONE5 => Some('˙'),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyboardLayout {
    Standard,
    ETen,
    Hsu,
    ETen26,
    HanyuPinyin,
}

impl KeyboardLayout {
    pub fn from_name(name: &str) -> Self {
        let lower = name.trim().to_ascii_lowercase();
        match lower.as_str() {
            "eten" => Self::ETen,
            "hsu" | "bpmfdtnlgkhjvcjvcrzasexuyhgeiawomnklldfjs" => Self::Hsu,
            "eten26" | "bpmfdtnlvkhgvcgycjqwsexuaorwiqzpmntlhfjkd" => Self::ETen26,
            "hanyupinyin" | "hanyu pinyin" | "hanyu-pinyin" | "pinyin" => Self::HanyuPinyin,
            _ => Self::Standard,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::ETen => "ETen",
            Self::Hsu => "Hsu",
            Self::ETen26 => "ETen26",
            Self::HanyuPinyin => "HanyuPinyin",
        }
    }

    pub const fn default_selection_keys(self) -> &'static str {
        match self {
            Self::Hsu => "asdfzxcv",
            Self::ETen26 => "asdfjkl;",
            _ => "123456789",
        }
    }

    pub fn key_to_components(self, key: char) -> &'static [u16] {
        match self {
            Self::Standard => match key {
                '1' => &[B], 'q' => &[P], 'a' => &[M], 'z' => &[F],
                '2' => &[D], 'w' => &[T], 's' => &[N], 'x' => &[L],
                'e' => &[G], 'd' => &[K], 'c' => &[H],
                'r' => &[J], 'f' => &[Q], 'v' => &[X],
                '5' => &[ZH], 't' => &[CH], 'g' => &[SH], 'b' => &[R],
                'y' => &[Z], 'h' => &[C], 'n' => &[S],
                'u' => &[I], 'j' => &[U], 'm' => &[UE],
                '8' => &[A], 'i' => &[O], 'k' => &[ER], ',' => &[E],
                '9' => &[AI], 'o' => &[EI], 'l' => &[AO], '.' => &[OU],
                '0' => &[AN], 'p' => &[EN], ';' => &[ANG], '/' => &[ENG],
                '-' => &[ERR],
                '3' => &[TONE3], '4' => &[TONE4], '6' => &[TONE2], '7' => &[TONE5],
                _ => &[],
            },
            Self::ETen => match key {
                'b' => &[B], 'p' => &[P], 'm' => &[M], 'f' => &[F],
                'd' => &[D], 't' => &[T], 'n' => &[N], 'l' => &[L],
                'v' => &[G], 'k' => &[K], 'h' => &[H],
                'g' => &[J], '7' => &[Q], 'c' => &[X],
                ',' => &[ZH], '.' => &[CH], '/' => &[SH], 'j' => &[R],
                ';' => &[Z], '\'' => &[C], 's' => &[S],
                'e' => &[I], 'x' => &[U], 'u' => &[UE],
                'a' => &[A], 'o' => &[O], 'r' => &[ER], 'w' => &[E],
                'i' => &[AI], 'q' => &[EI], 'z' => &[AO], 'y' => &[OU],
                '8' => &[AN], '9' => &[EN], '0' => &[ANG], '-' => &[ENG],
                '=' => &[ERR],
                '2' => &[TONE2], '3' => &[TONE3], '4' => &[TONE4], '1' => &[TONE5],
                _ => &[],
            },
            Self::Hsu => match key {
                'b' => &[B], 'p' => &[P], 'm' => &[M, AN], 'f' => &[F, TONE3],
                'd' => &[D, TONE2], 't' => &[T], 'n' => &[N, EN], 'l' => &[L, ENG, ERR],
                'g' => &[G, ER], 'k' => &[K, ANG], 'h' => &[H, O],
                'j' => &[J, ZH, TONE4], 'v' => &[Q, CH], 'c' => &[X, SH],
                'r' => &[R], 'z' => &[Z], 'a' => &[C, EI], 's' => &[S, TONE5],
                'e' => &[I, E], 'x' => &[U], 'u' => &[UE],
                'y' => &[A], 'i' => &[AI], 'w' => &[AO], 'o' => &[OU],
                _ => &[],
            },
            Self::ETen26 => match key {
                'b' => &[B], 'p' => &[P, OU], 'm' => &[M, AN], 'f' => &[F, TONE2],
                'd' => &[D, TONE5], 't' => &[T, ANG], 'n' => &[N, EN], 'l' => &[L, ENG],
                'v' => &[G, Q], 'k' => &[K, TONE4], 'h' => &[H, ERR],
                'g' => &[ZH, J], 'c' => &[SH, X], 'y' => &[CH],
                'j' => &[R, TONE3], 'q' => &[Z, EI], 'w' => &[C, E], 's' => &[S],
                'e' => &[I], 'x' => &[U], 'u' => &[UE],
                'a' => &[A], 'o' => &[O], 'r' => &[ER], 'i' => &[AI], 'z' => &[AO],
                _ => &[],
            },
            Self::HanyuPinyin => &[],
        }
    }

    pub fn component_to_key(self, comp: u16) -> Option<char> {
        if comp == 0 || self == Self::HanyuPinyin {
            return None;
        }
        // Fast table scan over printable ASCII keys used by the 4 Bopomofo layouts.
        const KEYS: &[u8] = b"1234567890-=qwertyuiopasdfghjkl;'zxcvbnm,./";
        for &b in KEYS {
            let k = b as char;
            if self.key_to_components(k).contains(&comp) {
                return Some(k);
            }
        }
        None
    }

    pub fn key_sequence_from_syllable(self, syl: BopomofoSyllable) -> String {
        let mut seq = String::with_capacity(4);
        for comp in [
            syl.consonant(),
            syl.middle_vowel(),
            syl.vowel(),
            syl.tone_marker(),
        ] {
            if comp != 0 {
                if let Some(k) = self.component_to_key(comp) {
                    seq.push(k);
                }
            }
        }
        seq
    }

    fn sequence_contains_i_or_ue(self, slice: &[u8]) -> bool {
        let i_k = self.component_to_key(I).map(|c| c as u8);
        let ue_k = self.component_to_key(UE).map(|c| c as u8);
        slice.iter().any(|&b| Some(b) == i_k || Some(b) == ue_k)
    }

    fn end_ahead_or_has_tone_key(self, ahead: &[u8]) -> bool {
        if ahead.is_empty() {
            return true;
        }
        let next = ahead[0] as char;
        for t in [TONE1, TONE2, TONE3, TONE4, TONE5] {
            if t != 0 && self.component_to_key(t) == Some(next) {
                return true;
            }
        }
        false
    }

    pub fn syllable_from_key_sequence(self, seq: &str) -> BopomofoSyllable {
        if self == Self::HanyuPinyin {
            return BopomofoSyllable::from_hanyu_pinyin(seq);
        }
        let bytes = seq.as_bytes();
        let mut syl = BopomofoSyllable(0);

        for (idx, &b) in bytes.iter().enumerate() {
            let before_has_i_ue = self.sequence_contains_i_or_ue(&bytes[..idx]);
            let ahead = &bytes[idx + 1..];
            let ahead_has_i_ue = self.sequence_contains_i_or_ue(ahead);
            let comps = self.key_to_components(b as char);
            if comps.is_empty() {
                continue;
            }
            if comps.len() == 1 {
                syl = syl.combine(BopomofoSyllable(comps[0]));
                continue;
            }
            let head = BopomofoSyllable(comps[0]);
            let follow = BopomofoSyllable(comps[1]);
            let ending = if comps.len() > 2 {
                BopomofoSyllable(comps[2])
            } else {
                follow
            };

            // I/UE + E rule
            if head.vowel() == E && follow.vowel() != E {
                syl = syl.combine(if before_has_i_ue { head } else { follow });
                continue;
            }
            if head.vowel() != E && follow.vowel() == E {
                syl = syl.combine(if before_has_i_ue { follow } else { head });
                continue;
            }

            // J/Q/X + I/UE rule
            if head.belongs_to_jqx_class() && !follow.belongs_to_jqx_class() {
                if !syl.is_empty() {
                    if ending != follow {
                        syl = syl.combine(ending);
                    }
                } else {
                    syl = syl.combine(if ahead_has_i_ue { head } else { follow });
                }
                continue;
            }
            if !head.belongs_to_jqx_class() && follow.belongs_to_jqx_class() {
                if !syl.is_empty() {
                    if ending != follow {
                        syl = syl.combine(ending);
                    }
                } else {
                    syl = syl.combine(if ahead_has_i_ue { follow } else { head });
                }
                continue;
            }

            // Single-char buffer heuristic
            if idx == 0 && bytes.len() == 1 {
                if head.has_vowel() || follow.has_tone_marker() || head.belongs_to_zcsr_class() {
                    syl = syl.combine(head);
                } else if follow.has_vowel() || ending.has_tone_marker() {
                    syl = syl.combine(follow);
                } else {
                    syl = syl.combine(ending);
                }
                continue;
            }

            if (syl.mask_type() & head.mask_type()) == 0
                && !self.end_ahead_or_has_tone_key(ahead)
            {
                syl = syl.combine(head);
            } else if self.end_ahead_or_has_tone_key(ahead)
                && head.belongs_to_zcsr_class()
                && syl.is_empty()
            {
                syl = syl.combine(head);
            } else if syl.mask_type() < follow.mask_type() {
                syl = syl.combine(follow);
            } else {
                syl = syl.combine(ending);
            }
        }

        if self == Self::Hsu {
            if syl.vowel() == ENG && !syl.has_consonant() && !syl.has_middle_vowel() {
                syl = syl.combine(BopomofoSyllable(ERR));
            } else if syl.consonant() == G && (syl.middle_vowel() == I || syl.middle_vowel() == UE)
            {
                syl = syl.combine(BopomofoSyllable(J));
            }
        }

        syl
    }
}

#[derive(Debug, Clone)]
pub struct BopomofoReadingBuffer {
    layout: KeyboardLayout,
    syllable: BopomofoSyllable,
    pinyin_seq: String,
}

impl BopomofoReadingBuffer {
    pub fn new(layout: KeyboardLayout) -> Self {
        Self {
            layout,
            syllable: BopomofoSyllable(0),
            pinyin_seq: String::new(),
        }
    }

    pub fn layout(&self) -> KeyboardLayout {
        self.layout
    }

    pub fn set_layout(&mut self, layout: KeyboardLayout) {
        if self.layout != layout {
            self.layout = layout;
            self.clear();
        }
    }

    pub fn clear(&mut self) {
        self.syllable = BopomofoSyllable(0);
        self.pinyin_seq.clear();
    }

    pub fn is_empty(&self) -> bool {
        if self.layout == KeyboardLayout::HanyuPinyin {
            self.pinyin_seq.is_empty() && self.syllable.is_empty()
        } else {
            self.syllable.is_empty()
        }
    }

    pub fn has_tone_marker(&self) -> bool {
        self.syllable.has_tone_marker()
    }

    pub fn syllable(&self) -> BopomofoSyllable {
        self.syllable
    }

    pub fn is_valid_key(&self, k: char) -> bool {
        if self.layout != KeyboardLayout::HanyuPinyin {
            return !self.layout.key_to_components(k).is_empty();
        }
        let lk = k.to_ascii_lowercase();
        if lk.is_ascii_lowercase() {
            if let Some(last) = self.pinyin_seq.bytes().last() {
                if (b'2'..=b'5').contains(&last) {
                    return false;
                }
            }
            return true;
        }
        !self.pinyin_seq.is_empty() && ('2'..='5').contains(&lk)
    }

    pub fn combine_key(&mut self, k: char) -> bool {
        if !self.is_valid_key(k) {
            return false;
        }
        if self.layout == KeyboardLayout::HanyuPinyin {
            self.pinyin_seq.push(k.to_ascii_lowercase());
            self.syllable = BopomofoSyllable::from_hanyu_pinyin(&self.pinyin_seq);
            return true;
        }
        let mut seq = self.layout.key_sequence_from_syllable(self.syllable);
        seq.push(k);
        self.syllable = self.layout.syllable_from_key_sequence(&seq);
        true
    }

    pub fn backspace(&mut self) {
        if self.layout == KeyboardLayout::HanyuPinyin {
            self.pinyin_seq.pop();
            self.syllable = BopomofoSyllable::from_hanyu_pinyin(&self.pinyin_seq);
            return;
        }
        let mut seq = self.layout.key_sequence_from_syllable(self.syllable);
        if seq.pop().is_some() {
            self.syllable = self.layout.syllable_from_key_sequence(&seq);
        }
    }

    pub fn composed_string(&self) -> String {
        if self.layout == KeyboardLayout::HanyuPinyin {
            self.pinyin_seq.clone()
        } else {
            self.syllable.composed_string()
        }
    }

    pub fn absolute_order_query_string(&self) -> String {
        self.syllable.absolute_order_string()
    }
}

/// Control-byte prefix (`0x1F`, outside ASCII `48..127` used by 79x79 Bopomofo keys)
/// for mid-sentence literal English/digit passthrough slots.
pub const PASSTHRU_KEY_PREFIX: &str = "\x1Fpassthru:";

/// Single Source of Truth distinguishing non-syllable lexicon keys (`_punctuation_*`, `_ctrl_*`,
/// `__property_*`, `\x1Fpassthru:*`, BOS/EOS/UNK) from valid 2-byte `79x79` Bopomofo `absolute_order_string` keys.
///
/// NOTE: Valid Bopomofo syllables with `order % 79 == 47` encode byte 0 as `48 + 47 = 95 ('_')`
/// (e.g. `在`="_d", `新`="_;", `話`="_`", `報`="_f", `促`="__"), so callers must NEVER test
/// `.starts_with('_')` to identify punctuation or metadata keys.
pub fn is_special_lexicon_key(k: &str) -> bool {
    matches!(k, "!" | "$" | "*")
        || k.starts_with(PASSTHRU_KEY_PREFIX)
        || k.starts_with("_punctuation_")
        || k.starts_with("_ctrl_")
        || k.starts_with("__property_")
        || k.starts_with(crate::cantonese::CANTONESE_KEY_PREFIX)
        || k.starts_with(crate::cantonese::CANTONESE_TONED_PREFIX)
        || k.starts_with("@CA:") // Defensive guard for retired legacy @CA: strings
        || k.starts_with(crate::cantonese::CANTONESE_REV_PREFIX)
        || k.starts_with(crate::cantonese::CANTONESE_PHRASE_TONES_PREFIX)
        || k.starts_with(crate::cantonese::CANTONESE_ANCHOR_PREFIX)
}

/// Returns `true` iff `k` is a valid non-empty single-syllable 2-byte `79x79` `absolute_order_string`.
pub fn is_single_syllable_key(k: &str) -> bool {
    let b = k.as_bytes();
    b.len() == 2
        && (48..48 + 79).contains(&b[0])
        && (48..48 + 79).contains(&b[1])
        && k != "00"
}

/// Converts a comma- or whitespace-separated Bopomofo reading (e.g. `"ㄋㄧˇ,ㄏㄠˇ"`)
/// into concatenated 2-byte absolute-order `qstring`.
pub fn parse_validated_reading_qstring(
    reading: &str,
    expected_syllables: usize,
    enforce_count: bool,
) -> Option<String> {
    let raw_tokens: Vec<&str> = if reading.contains(',') {
        reading.split(',').collect()
    } else {
        reading.split_whitespace().collect()
    };
    if raw_tokens.is_empty() {
        return None;
    }
    if enforce_count && raw_tokens.len() != expected_syllables {
        return None;
    }
    let mut built = String::with_capacity(raw_tokens.len() * 2);
    for raw in raw_tokens {
        let tok = raw.trim();
        if tok.is_empty() {
            return None;
        }
        let syl = BopomofoSyllable::from_composed_string(tok);
        if syl.is_empty() {
            return None;
        }
        if syl.composed_string().chars().count() != tok.chars().count() {
            return None;
        }
        built.push_str(&syl.absolute_order_string());
    }
    if built.is_empty() {
        None
    } else {
        Some(built)
    }
}

/// Decodes a 2N-byte absolute-order `qstring` into comma-separated composed Bopomofo (e.g. `"ㄋㄧˇ,ㄏㄠˇ"`).
pub fn qstring_to_bpmf_reading(qstring: &str) -> String {
    let bytes = qstring.as_bytes();
    if bytes.len() < 2 || bytes.len() % 2 != 0 {
        return String::new();
    }
    let mut parts = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.chunks_exact(2) {
        if let Ok(pair) = std::str::from_utf8(chunk) {
            let syl = BopomofoSyllable::from_absolute_order_string(pair);
            let comp = syl.composed_string();
            if !comp.is_empty() {
                parts.push(comp);
            }
        }
    }
    parts.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_standard_su3_cl3_and_roundtrip() {
        let mut buf = BopomofoReadingBuffer::new(KeyboardLayout::Standard);
        assert!(buf.combine_key('s'));
        assert!(buf.combine_key('u'));
        assert!(buf.combine_key('3'));
        assert_eq!(buf.composed_string(), "ㄋㄧˇ");
        assert!(buf.has_tone_marker());
        let abs = buf.absolute_order_query_string();
        assert_eq!(abs.len(), 2);
        let decoded = BopomofoSyllable::from_absolute_order_string(&abs);
        assert_eq!(decoded.composed_string(), "ㄋㄧˇ");
    }

    #[test]
    fn test_all_five_layouts_compose_ni3() {
        // Standard: su3 -> ㄋㄧˇ
        let s = KeyboardLayout::Standard.syllable_from_key_sequence("su3");
        assert_eq!(s.composed_string(), "ㄋㄧˇ");
        // ETen: ne3 -> ㄋㄧˇ
        let e = KeyboardLayout::ETen.syllable_from_key_sequence("ne3");
        assert_eq!(e.composed_string(), "ㄋㄧˇ");
        // Hsu: nef -> ㄋㄧˇ
        let h = KeyboardLayout::Hsu.syllable_from_key_sequence("nef");
        assert_eq!(h.composed_string(), "ㄋㄧˇ");
        // ETen26: nej -> ㄋㄧˇ
        let e26 = KeyboardLayout::ETen26.syllable_from_key_sequence("nej");
        assert_eq!(e26.composed_string(), "ㄋㄧˇ");
        // HanyuPinyin: ni3 -> ㄋㄧˇ
        let py = KeyboardLayout::HanyuPinyin.syllable_from_key_sequence("ni3");
        assert_eq!(py.composed_string(), "ㄋㄧˇ");
    }

    #[test]
    fn test_reading_qstring_validation() {
        let q = parse_validated_reading_qstring("ㄋㄧˇ,ㄏㄠˇ", 2, true).expect("valid");
        assert_eq!(q.len(), 4);
        assert_eq!(qstring_to_bpmf_reading(&q), "ㄋㄧˇ,ㄏㄠˇ");
        assert!(parse_validated_reading_qstring("ㄋㄧˇ", 2, true).is_none());
        assert!(parse_validated_reading_qstring("ㄋㄧˇ,invalid", 2, true).is_none());
    }

    #[test]
    fn test_underscore_leading_syllables_not_special() {
        for (bpmf, expected_q) in [
            ("ㄗㄞˋ", "_d"),
            ("ㄒㄧㄣ", "_;"),
            ("ㄏㄨㄚˋ", "_`"),
            ("ㄅㄠˋ", "_f"),
            ("ㄘㄨˋ", "__"),
        ] {
            let q = BopomofoSyllable::from_composed_string(bpmf).absolute_order_string();
            assert_eq!(q, expected_q, "expected {bpmf} -> {expected_q}");
            assert!(q.starts_with('_'));
            assert!(is_single_syllable_key(&q));
            assert!(!is_special_lexicon_key(&q));
        }
        assert!(is_special_lexicon_key("_punctuation_Standard_<"));
        assert!(is_special_lexicon_key("_ctrl_0"));
        assert!(is_special_lexicon_key("__property_ename"));
        assert!(is_special_lexicon_key("@C:hoeng-gong"));
        assert!(is_special_lexicon_key("@CT:jat6"));
        assert!(is_special_lexicon_key("@CA:mgs"));
        assert!(is_special_lexicon_key("@CI:mgs"));
        assert!(is_special_lexicon_key("@CR:香"));
        assert!(is_special_lexicon_key("@CP:aa-baa"));
        assert!(!is_single_syllable_key("_punctuation_<"));
        assert!(!is_single_syllable_key("00"));
    }
}
