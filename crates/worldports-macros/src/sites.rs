//! `sites!`: a library's table of sites, each a call of a world's part it labels, or a point.
//!
//! Design: .notes/design/WORLDPORTS.md §06

use proc_macro2::{Span, TokenStream, TokenTree};
use quote::quote;
use syn::{
    Error, Ident, Token, Type,
    ext::IdentExt,
    parenthesized,
    parse::{Parse, ParseStream, Parser},
    token,
};

use crate::calls;

/// What a site labels: one call of a part, or a point where the library calls nothing.
enum Label {
    /// `fs.sync_all`.
    Call { part: Ident, call: Ident },
    /// `point`: a bare point.
    Point,
    /// `point(T)`: a payload point, with its payload's type.
    Payload(Type),
}

/// One row: `quotes.save: fs.sync_all`, `quotes.published: point`.
struct Row {
    site: Vec<Ident>,
    label: Label,
}

/// The macro's whole input: the path of the contract crate, then the rows, and the errors of
/// meaning its rows had.
struct Table {
    krate: TokenStream,
    rows: Vec<Row>,
    errors: Option<Error>,
}

/// Adds `next` to the errors gathered so far, so one compile reports every bad row.
fn add_error(errors: &mut Option<Error>, next: Error) {
    match errors {
        Some(e) => e.combine(next),
        None => *errors = Some(next),
    }
}

/// Passes over the rest of a refused row, to and past the comma after it.
fn skip_row(input: ParseStream<'_>) -> syn::Result<()> {
    while !input.is_empty() && !input.peek(Token![,]) {
        input.parse::<TokenTree>()?;
    }
    if !input.is_empty() {
        input.parse::<Token![,]>()?;
    }
    Ok(())
}

/// Reads the comma that ends a row, unless the row was the last.
fn end_row(input: ParseStream<'_>) -> syn::Result<()> {
    if !input.is_empty() {
        input.parse::<Token![,]>().map_err(|e| Error::new(e.span(), "expected `,` between two sites"))?;
    }
    Ok(())
}

/// `a.b.c`: one or more identifiers joined by dots.
fn dotted(input: ParseStream<'_>) -> syn::Result<Vec<Ident>> {
    let mut out = vec![input.call(Ident::parse_any)?];
    while input.peek(Token![.]) {
        input.parse::<Token![.]>()?;
        out.push(input.call(Ident::parse_any)?);
    }
    Ok(out)
}

/// `krate: <path>;`, written by `worldports::sites!` with its `$crate`.
fn krate(input: ParseStream<'_>) -> syn::Result<TokenStream> {
    let key = input.call(Ident::parse_any)?;
    if key != "krate" {
        return Err(Error::new(key.span(), "`sites_impl!` is reached through `worldports::sites!`"));
    }
    input.parse::<Token![:]>()?;
    let mut path = TokenStream::new();
    while !input.peek(Token![;]) {
        path.extend([input.parse::<TokenTree>()?]);
    }
    input.parse::<Token![;]>()?;
    Ok(path)
}

/// Checks a site's name: two or more ASCII segments, the first not a part's name.
fn site_error(site: &[Ident]) -> Option<Error> {
    if let Some(bad) = site.iter().find(|s| !s.unraw().to_string().chars().all(|c| c.is_ascii_alphanumeric() || c == '_')) {
        return Some(Error::new(
            bad.span(),
            format!("`{bad}` is not ASCII: a test names a site in its own data (a fault on `quotes.save`), so a site takes ASCII letters, digits and `_`"),
        ));
    }
    if site.len() < 2 {
        return Some(Error::new(site[0].span(), "a site is `<library>.<site>` (`quotes.save`)"));
    }
    let library = site[0].unraw().to_string();
    calls::PART_NAMES.contains(&library.as_str()).then(|| {
        Error::new(
            site[0].span(),
            format!("`{library}` is a part of the world: a site is named under its library's own name (`quotes.save`), so a name says whether it is a part's call or a library's site"),
        )
    })
}

/// Reads what a site labels, after its `:`. `Ok(None)` is a refused row, its error added.
fn label(input: ParseStream<'_>, errors: &mut Option<Error>) -> syn::Result<Option<Label>> {
    if input.fork().call(Ident::parse_any).is_ok_and(|i| i == "point") && !input.peek2(Token![.]) {
        input.call(Ident::parse_any)?;
        if !input.peek(token::Paren) {
            return Ok(Some(Label::Point));
        }
        let inner;
        parenthesized!(inner in input);
        let whole: TokenStream = inner.fork().parse()?;
        return match inner.parse::<Type>() {
            Ok(t) if inner.is_empty() => Ok(Some(Label::Payload(t))),
            Ok(_) | Err(_) => {
                add_error(errors, Error::new_spanned(whole, "a payload point names one type, its payload's: `point(QuoteBatch)`"));
                // The rest of the parentheses, read so syn reports no second error.
                inner.parse::<TokenStream>()?;
                Ok(None)
            }
        };
    }
    let call = dotted(input)?;
    let [part, call] = <[Ident; 2]>::try_from(call).map_err(|c| {
        Error::new(
            c[0].span(),
            "a site labels one call of a part, `<part>.<call>` (`fs.sync_all`), or is a point: `point`, or `point(T)` with a payload",
        )
    })?;
    let part_name = part.unraw().to_string();
    if !calls::PARTS.contains(&part_name.as_str()) {
        add_error(
            errors,
            Error::new(
                part.span(),
                format!("`{part}` is not a part a site labels; a site labels a call of one of: {}", calls::PARTS.join(", ")),
            ),
        );
        return Ok(None);
    }
    let known = calls::of(&part_name);
    if !known.contains(&call.unraw().to_string().as_str()) {
        add_error(errors, Error::new(call.span(), format!("`{call}` is not a call of {part}; its calls: {}", known.join(", "))));
        return Ok(None);
    }
    Ok(Some(Label::Call { part, call }))
}

impl Parse for Table {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let krate = krate(input)?;
        let mut rows = vec![];
        // A row's errors of meaning are gathered and the row skipped; a syntax error ends the
        // table (`?`).
        let mut errors: Option<Error> = None;
        while !input.is_empty() {
            let site = dotted(input)?;
            if let Some(e) = site_error(&site) {
                add_error(&mut errors, e);
                skip_row(input)?;
                continue;
            }
            input
                .parse::<Token![:]>()
                .map_err(|e| Error::new(e.span(), "expected `:` and the call the site labels: `quotes.save: fs.sync_all`"))?;
            match label(input, &mut errors)? {
                Some(label) => {
                    rows.push(Row { site, label });
                    end_row(input)?;
                }
                None => skip_row(input)?,
            }
        }
        Ok(Self { krate, rows, errors })
    }
}

/// `sync_all` → `SyncAll`: the marker type of a call.
fn camel(call: &str) -> String {
    call.split('_')
        .map(|w| {
            let mut c = w.chars();
            c.next().map_or_else(String::new, |f| f.to_ascii_uppercase().to_string() + c.as_str())
        })
        .collect()
}

/// `quotes.save: fs.sync_all` becomes `pub const SAVE: Site<fs_calls::SyncAll>` in a module
/// `sites`, named by the site's last segment; the module also holds `TABLE` and the name marker.
pub(crate) fn expand(input: TokenStream) -> TokenStream {
    let Table { krate, rows, errors } = match Table::parse.parse2(input) {
        Ok(t) => t,
        Err(e) => return e.to_compile_error(),
    };
    let mut seen: Vec<String> = vec![];
    let mut errors = errors;
    let mut consts = vec![];
    let mut rows_out = vec![];
    for Row { site, label } in &rows {
        let Some(last) = site.last().map(IdentExt::unraw) else { continue };
        let name = last.to_string().to_uppercase();
        if seen.contains(&name) {
            add_error(&mut errors, Error::new(last.span(), format!("two sites end in `{last}`: each names one constant, `sites::{name}`")));
            continue;
        }
        seen.push(name.clone());
        let id = Ident::new(&name, last.span());
        let full = site.iter().map(|s| s.unraw().to_string()).collect::<Vec<_>>().join(".");
        let (doc, entry, marker) = match label {
            Label::Call { part, call } => {
                let (part, call) = (part.unraw(), call.unraw());
                let module = Ident::new(&format!("{part}_calls"), part.span());
                let marker = Ident::new(&camel(&call.to_string()), call.span());
                (
                    format!("The site `{full}`: a labelled `{part}.{call}`, `w.at(sites::{name}).{call}(..)`."),
                    format!("{part}.{call}"),
                    quote!(#krate::#module::#marker),
                )
            }
            Label::Point => (format!("The point `{full}`: `w.at(sites::{name}).reach()`."), "point".to_owned(), quote!(#krate::Point)),
            Label::Payload(ty) => (
                format!("The payload point `{full}`: `w.at(sites::{name}).reach_with(&mut payload)`."),
                "point".to_owned(),
                quote!(#krate::Point<#ty>),
            ),
        };
        rows_out.push(quote!((#full, #entry)));
        consts.push(quote! {
            #[doc = #doc]
            pub const #id: #krate::Site<#marker> = #krate::Site::__new(#full);
        });
    }
    if let Some(e) = errors {
        return e.to_compile_error();
    }
    let names: Vec<String> = rows.iter().map(|r| r.site.iter().map(|s| s.unraw().to_string()).collect::<Vec<_>>().join(".")).collect();
    let marker = format!("worldports-sites[{}]", names.join(" "));
    let module = Ident::new("sites", Span::call_site());
    quote! {
        /// This library's sites: each a call of a world's part it labels, or a point
        /// (`w.at(sites::SAVE).sync_all(&file)`).
        pub mod #module {
            // A payload's type is written where the table is: it resolves as it would there.
            #[allow(unused_imports, reason = "only a payload point's type needs the parent's names")]
            use super::*;
            #(#consts)*
            /// Every site of this table, as `(site, call entry)` rows. A build with worldports'
            /// `site_tables` feature links it where `Sites::linked()` reads it; any other build
            /// carries none of it.
            #[allow(dead_code, reason = "a simulator reads the table; the library need not")]
            pub const TABLE: #krate::Sites = #krate::Sites::__new(&[#(#rows_out),*]);
            /// The table's site names, for a scan of the library's compiled crate: kept in its
            /// metadata, used by no code, so no binary links it.
            #[doc(hidden)]
            #[allow(dead_code, reason = "read by a scan of the crate, not by code")]
            pub const __WORLDPORTS_SITE_NAMES: &str = #marker;
            #krate::__link_sites!(TABLE);
        }
    }
}

#[cfg(test)]
mod tests {
    use proc_macro2::TokenStream;
    use quote::quote;

    use super::{camel, expand};

    fn expanded(rows: TokenStream) -> String {
        expand(quote!(krate: ::worldports; #rows)).to_string()
    }

    #[test]
    fn a_call_becomes_a_constant_named_by_its_last_segment() {
        let out = expanded(quote!(quotes.save: fs.sync_all));
        assert!(out.contains("pub const SAVE : :: worldports :: Site < :: worldports :: fs_calls :: SyncAll >"), "{out}");
        assert!(out.contains(r#"("quotes.save" , "fs.sync_all")"#), "{out}");
        assert!(out.contains(r#""worldports-sites[quotes.save]""#), "{out}");
        assert!(out.contains(":: worldports :: __link_sites ! (TABLE)"), "{out}");
    }

    #[test]
    fn points_label_no_call() {
        let out = expanded(quote!(quotes.published: point, quotes.before_swap: point(QuoteBatch),));
        assert!(out.contains("pub const PUBLISHED : :: worldports :: Site < :: worldports :: Point >"), "{out}");
        assert!(out.contains("pub const BEFORE_SWAP : :: worldports :: Site < :: worldports :: Point < QuoteBatch > >"), "{out}");
        assert!(out.contains(r#"("quotes.published" , "point") , ("quotes.before_swap" , "point")"#), "{out}");
        assert!(out.contains(r#""worldports-sites[quotes.published quotes.before_swap]""#), "{out}");
    }

    #[test]
    fn an_empty_table_has_no_rows() {
        let out = expanded(quote!());
        assert!(out.contains(":: worldports :: Sites :: __new (& [])"), "{out}");
        assert!(out.contains(r#""worldports-sites[]""#), "{out}");
    }

    #[test]
    fn every_bad_row_is_reported_and_the_good_ones_are_kept_out() {
        let out = expanded(quote!(fs.save: fs.sync_all, quotes.save: fs.fsync, quotes.lock: shmem.open, quotes.ok: env.var));
        assert!(out.contains("is a part of the world"), "{out}");
        assert!(out.contains("`fsync` is not a call of fs"), "{out}");
        assert!(out.contains("`shmem` is not a part a site labels"), "{out}");
        assert!(!out.contains("pub mod"), "{out}");
    }

    #[test]
    fn a_site_has_two_segments_or_more() {
        assert!(expanded(quote!(save: fs.sync_all)).contains("a site is `<library>.<site>`"));
        assert!(expanded(quote!(quotes.feed.save: fs.sync_all)).contains(r#"("quotes.feed.save" , "fs.sync_all")"#));
    }

    #[test]
    fn only_a_bare_point_is_a_point() {
        let out = expanded(quote!(quotes.save: sync_all));
        assert!(out.contains("a site labels one call of a part"), "{out}");
        let out = expanded(quote!(quotes.save: point.reach));
        assert!(out.contains("`point` is not a part a site labels"), "{out}");
    }

    #[test]
    fn a_payload_point_names_one_type() {
        let out = expanded(quote!(quotes.before_swap: point(Vec<f64>, u32)));
        assert!(out.contains("a payload point names one type"), "{out}");
        assert!(!out.contains("pub mod"), "{out}");
    }

    #[test]
    fn the_input_must_come_through_the_shim() {
        let out = expand(quote!(quotes.save: fs.sync_all)).to_string();
        assert!(out.contains("reached through `worldports::sites!`"), "{out}");
    }

    #[test]
    fn camel_case_joins_the_words() {
        assert_eq!(camel("sync_all"), "SyncAll");
        assert_eq!(camel("mlock2"), "Mlock2");
        assert_eq!(camel("spin_wait64"), "SpinWait64");
        assert_eq!(camel("open"), "Open");
    }
}
