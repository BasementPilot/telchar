//! Symbol dictionaries (ITU-T T.88, 6.5) and text regions (6.4).

use super::bitmap::{Bitmap, Budget, Operator};
use super::generic::{GenericParams, RefinementParams, decode_generic, decode_generic_mmr, decode_refinement};
use super::huffman::Huffman;
use super::{bad, log2_ceil};
use crate::bits::BitReader;
use crate::mq::{Context, MqDecoder};
use std::rc::Rc;
use telchar_syntax::{Error, ErrorKind, Result};

/// The numbers that are coded with contexts of their own (Annex A).
#[derive(Debug, Clone, Copy)]
enum Number {
    Instances,
    DeltaHeight,
    DeltaS,
    DeltaT,
    DeltaWidth,
    Export,
    FirstS,
    T,
    RefineHeight,
    RefineWidth,
    RefineX,
    RefineY,
    Refine,
}

/// The states of the arithmetic decoders for numbers.
struct Numbers {
    contexts: Vec<[Context; 512]>,
    symbols: Vec<Context>,
    symbol_length: u32,
}

impl Numbers {
    fn new(symbol_length: u32, budget: &mut Budget) -> Result<Self> {
        if symbol_length > 24 {
            return Err(Error::new(ErrorKind::LimitExceeded, "JBIG2 data refers to too many symbols"));
        }
        budget.take(1 << symbol_length)?;
        Ok(Self { contexts: vec![[0; 512]; 13], symbols: vec![0; 1 << symbol_length], symbol_length })
    }

    /// Decodes a number (A.2); `None` is the value "out of band".
    fn decode(&mut self, mq: &mut MqDecoder<'_>, number: Number) -> Option<i64> {
        let contexts = &mut self.contexts[number as usize];
        let mut before = 1;
        let mut bit = || {
            let bit = mq.decode(&mut contexts[before]);
            before = if before < 256 { before << 1 } else { (before << 1 & 511) | 256 } | bit as usize;
            bit
        };
        let negative = bit() == 1;
        // Table A.1: the number of bits and the first value.
        let (mut length, mut low) = (2, 0);
        for next in [(4, 4), (6, 20), (8, 84), (12, 340), (32, 4436)] {
            if bit() == 0 {
                break;
            }
            (length, low) = next;
        }
        let value = low + (0..length).fold(0i64, |value, _| value << 1 | i64::from(bit()));
        match (negative, value) {
            (false, value) => Some(value),
            (true, 0) => None,
            (true, value) => Some(-value),
        }
    }

    /// Decodes the number of a symbol (A.3).
    fn symbol(&mut self, mq: &mut MqDecoder<'_>) -> usize {
        let mut before = 1;
        for _ in 0..self.symbol_length {
            before = before << 1 | mq.decode(&mut self.symbols[before]) as usize;
        }
        before - (1 << self.symbol_length)
    }
}

/// How the numbers of symbols are coded with Huffman codes.
pub(super) enum SymbolCodes {
    Table(Huffman),
    Fixed(u32),
}

/// The tables of a text region (7.4.3.1.6).
pub(super) struct TextTables {
    pub(super) first_s: Huffman,
    pub(super) delta_s: Huffman,
    pub(super) delta_t: Huffman,
    pub(super) refine_width: Huffman,
    pub(super) refine_height: Huffman,
    pub(super) refine_x: Huffman,
    pub(super) refine_y: Huffman,
    pub(super) refine_size: Huffman,
    pub(super) symbols: SymbolCodes,
}

/// Where the numbers come from.
enum Coder<'a, 'b> {
    Arithmetic { mq: &'b mut MqDecoder<'a>, numbers: &'b mut Numbers },
    Huffman { data: &'a [u8], bits: &'b mut BitReader<'a>, tables: &'b TextTables },
}

fn required(number: Option<i64>) -> Result<i64> {
    number.ok_or_else(|| bad("JBIG2 data has no number where one is required"))
}

impl Coder<'_, '_> {
    fn optional(&mut self, number: Number) -> Result<Option<i64>> {
        match self {
            Self::Arithmetic { mq, numbers } => Ok(numbers.decode(mq, number)),
            Self::Huffman { bits, tables, .. } => match number {
                Number::DeltaS => &tables.delta_s,
                Number::DeltaT => &tables.delta_t,
                Number::RefineWidth => &tables.refine_width,
                Number::RefineHeight => &tables.refine_height,
                Number::RefineX => &tables.refine_x,
                Number::RefineY => &tables.refine_y,
                _ => &tables.first_s,
            }
            .decode(bits),
        }
    }

    fn number(&mut self, number: Number) -> Result<i64> {
        required(self.optional(number)?)
    }

    /// A number that has `length` bits if it is not coded arithmetically.
    fn bits(&mut self, number: Number, length: u32) -> Result<i64> {
        match self {
            Self::Arithmetic { mq, numbers } => required(numbers.decode(mq, number)),
            Self::Huffman { bits, .. } => {
                let value = bits.peek(length);
                bits.at += length as usize;
                Ok(i64::from(value))
            }
        }
    }

    fn symbol(&mut self) -> Result<usize> {
        match self {
            Self::Arithmetic { mq, numbers } => Ok(numbers.symbol(mq)),
            Self::Huffman { bits, tables, .. } => match &tables.symbols {
                SymbolCodes::Table(table) => Ok(table.number(bits)? as usize),
                SymbolCodes::Fixed(length) => {
                    let mut value = 0;
                    for _ in 0..*length {
                        value = value << 1 | usize::from(bits.bit());
                    }
                    Ok(value)
                }
            },
        }
    }

    /// Whether more was read than there is.
    fn is_over(&self) -> bool {
        match self {
            Self::Arithmetic { mq, .. } => mq.is_over(),
            Self::Huffman { bits, .. } => bits.is_over(),
        }
    }

    /// Decodes the refinement of a symbol.
    fn refinement(
        &mut self,
        contexts: &mut [Context],
        size: (usize, usize),
        reference: &Bitmap,
        offset: (i64, i64),
        params: &RefinementParams,
        budget: &mut Budget,
    ) -> Result<Bitmap> {
        match self {
            Self::Arithmetic { mq, .. } => decode_refinement(mq, contexts, size, reference, offset, params, budget),
            Self::Huffman { data, bits, tables } => {
                let length = tables.refine_size.number(bits)?;
                bits.align();
                let start = bits.at / 8;
                let end = usize::try_from(length).ok().and_then(|length| start.checked_add(length));
                let part = end.and_then(|end| data.get(start..end));
                let part = part.ok_or_else(|| bad("a refined symbol is longer than its data"))?;
                bits.at += part.len() * 8;
                let mut mq = MqDecoder::new(part);
                decode_refinement(&mut mq, contexts, size, reference, offset, params, budget)
            }
        }
    }
}

fn size(value: i64) -> Result<usize> {
    let size = usize::try_from(value).ok().filter(|size| *size <= 1 << 31);
    size.ok_or_else(|| bad("a symbol has an impossible size"))
}

/// The parameters of text regions (Table 9) that are not those of their
/// coding.
pub(super) struct TextParams {
    pub(super) size: (usize, usize),
    pub(super) instances: u32,
    /// The logarithm of the height of strips.
    pub(super) strip: u32,
    pub(super) background: bool,
    pub(super) operator: Operator,
    pub(super) transposed: bool,
    /// The corner of symbols that has the given place.
    pub(super) right: bool,
    pub(super) bottom: bool,
    pub(super) offset: i64,
    /// `None`: symbols are not refined.
    pub(super) refinement: Option<RefinementParams>,
}

fn decode_text(
    coder: &mut Coder<'_, '_>,
    contexts: &mut [Context],
    params: &TextParams,
    symbols: &[Rc<Bitmap>],
    budget: &mut Budget,
) -> Result<Bitmap> {
    let over = || bad("the data of a text region end too early");
    let mut out = budget.bitmap(params.size.0, params.size.1)?;
    if params.background {
        out.data.fill(1);
    }
    let mut strip = -(coder.number(Number::DeltaT)? << params.strip);
    let (mut first_s, mut done) = (0, 0);
    while done < params.instances {
        strip += coder.number(Number::DeltaT)? << params.strip;
        first_s += coder.number(Number::FirstS)?;
        let mut s = first_s;
        loop {
            if coder.is_over() {
                return Err(over());
            }
            let t = strip + if params.strip == 0 { 0 } else { coder.bits(Number::T, params.strip)? };
            let id = coder.symbol()?;
            let symbol = symbols.get(id).ok_or_else(|| bad("a text region has an unknown symbol"))?;
            let mut symbol = Rc::clone(symbol);
            if let Some(refinement) = &params.refinement
                && coder.bits(Number::Refine, 1)? != 0
            {
                let width = coder.number(Number::RefineWidth)?;
                let height = coder.number(Number::RefineHeight)?;
                let (x, y) = (coder.number(Number::RefineX)?, coder.number(Number::RefineY)?);
                let new = (size(symbol.width as i64 + width)?, size(symbol.height as i64 + height)?);
                let offset = ((width >> 1) + x, (height >> 1) + y);
                symbol = Rc::new(coder.refinement(contexts, new, &symbol, offset, refinement, budget)?);
            }
            let (width, height) = (symbol.width as i64, symbol.height as i64);
            let (advance, before) =
                if params.transposed { (height - 1, params.bottom) } else { (width - 1, params.right) };
            if before {
                s += advance;
            }
            let (x, y) = if params.transposed { (t, s) } else { (s, t) };
            let x = if params.right { x - width + 1 } else { x };
            let y = if params.bottom { y - height + 1 } else { y };
            budget.draws(&symbol)?;
            out.draw(&symbol, x, y, params.operator);
            if !before {
                s += advance;
            }
            done += 1;
            match coder.optional(Number::DeltaS)? {
                Some(delta) if done < params.instances => s += delta + params.offset,
                _ => break,
            }
        }
    }
    if coder.is_over() { Err(over()) } else { Ok(out) }
}

/// Decodes the data of a text region segment.
pub(super) fn decode_text_region(
    data: &[u8],
    tables: Option<&TextTables>,
    params: &TextParams,
    symbols: &[Rc<Bitmap>],
    budget: &mut Budget,
) -> Result<Bitmap> {
    let mut contexts = RefinementParams::contexts();
    if let Some(tables) = tables {
        let mut bits = BitReader::new(data);
        let mut coder = Coder::Huffman { data, bits: &mut bits, tables };
        return decode_text(&mut coder, &mut contexts, params, symbols, budget);
    }
    let mut mq = MqDecoder::new(data);
    let mut numbers = Numbers::new(log2_ceil(symbols.len()), budget)?;
    let mut coder = Coder::Arithmetic { mq: &mut mq, numbers: &mut numbers };
    decode_text(&mut coder, &mut contexts, params, symbols, budget)
}

/// The tables of a symbol dictionary (7.4.2.1.6).
pub(super) struct DictionaryTables {
    pub(super) delta_height: Huffman,
    pub(super) delta_width: Huffman,
    pub(super) bitmap_size: Huffman,
    pub(super) instances: Huffman,
}

pub(super) struct DictionaryParams {
    pub(super) new_symbols: u32,
    pub(super) exported_symbols: u32,
    pub(super) generic: GenericParams,
    /// Present if all symbols are made from others.
    pub(super) refinement: Option<RefinementParams>,
}

/// The states of the decoders for bitmaps, which the next dictionary can use.
#[derive(Debug, Clone)]
pub(super) struct BitmapContexts {
    pub(super) generic: Vec<Context>,
    pub(super) refinement: Vec<Context>,
}

impl BitmapContexts {
    pub(super) fn new() -> Self {
        Self { generic: GenericParams::contexts(), refinement: RefinementParams::contexts() }
    }
}

/// Decodes a symbol dictionary and returns the exported symbols.
pub(super) fn decode_dictionary(
    data: &[u8],
    tables: Option<&DictionaryTables>,
    params: &DictionaryParams,
    input: Vec<Rc<Bitmap>>,
    contexts: &mut BitmapContexts,
    budget: &mut Budget,
) -> Result<Vec<Rc<Bitmap>>> {
    let over = || bad("the data of a symbol dictionary end too early");
    let total = input.len().saturating_add(params.new_symbols as usize);
    let code_length = log2_ceil(total);
    // Only one of the two decoders is used.
    let mut mq = MqDecoder::new(if tables.is_some() { &[] } else { data });
    let mut numbers = Numbers::new(if tables.is_some() { 0 } else { code_length }, budget)?;
    let mut bits = BitReader::new(data);
    // Table 17.
    let text_tables = TextTables {
        first_s: Huffman::standard(6)?,
        delta_s: Huffman::standard(8)?,
        delta_t: Huffman::standard(11)?,
        refine_width: Huffman::standard(15)?,
        refine_height: Huffman::standard(15)?,
        refine_x: Huffman::standard(15)?,
        refine_y: Huffman::standard(15)?,
        refine_size: Huffman::standard(1)?,
        symbols: SymbolCodes::Fixed(code_length.max(1)),
    };

    let mut symbols = input;
    let mut class_height = 0;
    while symbols.len() < total {
        class_height += match tables {
            Some(tables) => tables.delta_height.number(&mut bits)?,
            None => required(numbers.decode(&mut mq, Number::DeltaHeight))?,
        };
        let height = size(class_height)?;
        let (mut class_width, mut widths) = (0, Vec::new());
        loop {
            if mq.is_over() || bits.is_over() {
                return Err(over());
            }
            let delta = match tables {
                Some(tables) => tables.delta_width.decode(&mut bits)?,
                None => numbers.decode(&mut mq, Number::DeltaWidth),
            };
            let Some(delta) = delta else { break };
            if symbols.len() + widths.len() >= total {
                return Err(bad("a symbol dictionary has more symbols than stated"));
            }
            class_width += delta;
            let width = size(class_width)?;
            let Some(refinement) = &params.refinement else {
                if tables.is_some() {
                    widths.push(width);
                } else {
                    let (generic, size) = (&mut contexts.generic, (width, height));
                    let bitmap = decode_generic(&mut mq, generic, size, &params.generic, None, budget)?;
                    symbols.push(Rc::new(bitmap));
                }
                continue;
            };
            let instances = match tables {
                Some(tables) => tables.instances.number(&mut bits)?,
                None => required(numbers.decode(&mut mq, Number::Instances))?,
            };
            let mut coder = match tables {
                Some(_) => Coder::Huffman { data, bits: &mut bits, tables: &text_tables },
                None => Coder::Arithmetic { mq: &mut mq, numbers: &mut numbers },
            };
            let bitmap = if instances == 1 {
                let id = coder.symbol()?;
                let offset = (coder.number(Number::RefineX)?, coder.number(Number::RefineY)?);
                let symbol = symbols.get(id).ok_or_else(|| bad("a symbol refines an unknown one"))?;
                coder.refinement(&mut contexts.refinement, (width, height), symbol, offset, refinement, budget)?
            } else {
                let text = TextParams {
                    size: (width, height),
                    instances: u32::try_from(instances).map_err(|_| bad("a symbol consists of too many others"))?,
                    strip: 0,
                    background: false,
                    operator: Operator::Or,
                    transposed: false,
                    right: false,
                    bottom: false,
                    offset: 0,
                    refinement: Some(refinement.clone()),
                };
                decode_text(&mut coder, &mut contexts.refinement, &text, &symbols, budget)?
            };
            symbols.push(Rc::new(bitmap));
        }
        if let Some(tables) = tables
            && params.refinement.is_none()
        {
            let total_width = widths.iter().try_fold(0usize, |sum, width| sum.checked_add(*width));
            let total_width = total_width.ok_or_else(|| bad("symbols are too wide"))?;
            let length = tables.bitmap_size.number(&mut bits)?;
            bits.align();
            let class = collective_bitmap(data, &mut bits, size(length)?, (total_width, height), budget)?;
            let mut x = 0;
            for width in widths {
                symbols.push(Rc::new(class.part(x, 0, width, height, budget)?));
                x += width as i64;
            }
        }
    }

    // 6.5.10
    let export = Huffman::standard(1)?;
    let (mut exported, mut index, mut is_exported) = (Vec::new(), 0, false);
    while index < total {
        if mq.is_over() || bits.is_over() {
            return Err(over());
        }
        let run = match tables {
            Some(_) => export.number(&mut bits)?,
            None => required(numbers.decode(&mut mq, Number::Export))?,
        };
        let end = usize::try_from(run).ok().and_then(|run| index.checked_add(run)).filter(|end| *end <= total);
        let end = end.ok_or_else(|| bad("a symbol dictionary exports more symbols than it has"))?;
        if is_exported {
            exported.extend_from_slice(&symbols[index..end]);
        }
        (index, is_exported) = (end, !is_exported);
    }
    if exported.len() != params.exported_symbols as usize {
        return Err(bad("a symbol dictionary does not export the stated number of symbols (T.88, 6.5.10)"));
    }
    Ok(exported)
}

/// The symbols of a height class beside each other (6.5.9).
fn collective_bitmap(
    data: &[u8],
    bits: &mut BitReader<'_>,
    length: usize,
    (width, height): (usize, usize),
    budget: &mut Budget,
) -> Result<Bitmap> {
    let row = width.div_ceil(8);
    let stored = length == 0;
    let length = if stored { row.saturating_mul(height) } else { length };
    let start = bits.at / 8;
    let part = start.checked_add(length).and_then(|end| data.get(start..end));
    let part = part.ok_or_else(|| bad("the symbols of a dictionary are longer than its data"))?;
    bits.at += length * 8;
    if !stored {
        return Ok(decode_generic_mmr(part, (width, height), budget)?.0);
    }
    let mut bitmap = budget.bitmap(width, height)?;
    if width > 0 {
        for (to, from) in bitmap.data.chunks_exact_mut(width).zip(part.chunks_exact(row)) {
            to.iter_mut().enumerate().for_each(|(x, pixel)| *pixel = from[x / 8] >> (7 - x % 8) & 1);
        }
    }
    Ok(bitmap)
}
