//! PDF lexical conventions and object syntax (ISO 32000-2:2020 clauses 7.2 and 7.3,
//! including errata #300, #327 and #379).
//!
//! ```
//! use telchar_syntax::{parse_object, to_vec, Object};
//!
//! let obj = parse_object(b"<</Type /Example /Kids [1 0 R] /Name (Brillig)>>").unwrap();
//! let dict = obj.as_dictionary().unwrap();
//! assert!(dict.has_type("Example"));
//! assert_eq!(to_vec(&obj).unwrap(), b"<</Type /Example /Kids [1 0 R] /Name (Brillig)>>");
//! ```
#![forbid(unsafe_code)]

pub mod chars;
pub mod date;
pub mod error;
pub mod lexer;
pub mod object;
pub mod parser;
pub mod serialize;
pub mod text;

pub use date::{PdfDate, UtOffset};
pub use error::{Error, ErrorKind, Result};
pub use lexer::{Lexer, Token, TokenKind};
pub use object::{
    Dictionary, IndirectBody, IndirectObject, MAX_GENERATION, Name, Object, ObjectId, PdfString, Stream, StringFormat,
};
pub use parser::{Item, Parser, ParserOptions, parse_indirect_object, parse_object};
pub use serialize::{to_vec, write_indirect_object, write_object};
pub use text::{TextString, decode_text_string, encode_text_string, read_text_string};
