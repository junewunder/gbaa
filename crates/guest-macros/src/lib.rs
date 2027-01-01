//! `#[stack(0x14)]`, on a printed function: it has that many bytes of the
//! game's stack while it runs, so that what it calls and its own locals
//! there are where the machine has them.

use proc_macro::{Delimiter, TokenStream, TokenTree};

#[proc_macro_attribute]
pub fn stack(bytes: TokenStream, function: TokenStream) -> TokenStream {
    let mut all: Vec<TokenTree> = function.into_iter().collect();
    let Some(TokenTree::Group(body)) = all.pop() else {
        panic!("#[stack] is for a function");
    };
    assert_eq!(
        body.delimiter(),
        Delimiter::Brace,
        "#[stack] is for a function"
    );
    let first = format!("let g: &mut Game = &mut guest::Frame::new(g, {bytes});");
    let mut new: TokenStream = first.parse().unwrap();
    new.extend(body.stream());
    let body = proc_macro::Group::new(Delimiter::Brace, new);
    all.push(TokenTree::Group(body));
    all.into_iter().collect()
}
