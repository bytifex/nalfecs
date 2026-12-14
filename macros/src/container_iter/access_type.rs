use proc_macro2::Span;
use syn::parse::{Parse, ParseStream};

mod keyword {
    syn::custom_keyword!(changed);
    syn::custom_keyword!(track);
}

/// One entry of a component list: `A`, `mut A`, `?A`, `?mut A`, `changed A`,
/// `track mut A` or `?track mut A`.
pub struct AccessType {
    pub ty: syn::Type,
    /// `mut`: written.
    pub mutable: bool,
    /// `?`: the view also covers object types without this component.
    pub optional: bool,
    /// `track mut`: written through `Mut`s, which record the changes.
    pub tracked: bool,
    /// `changed`: only objects whose component changed since the view's
    /// `since` tick. Where it was written, for errors.
    pub changed: Option<Span>,
}

impl Parse for AccessType {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let optional = input.parse::<Option<syn::Token![?]>>()?;
        // `changed::Type` and `track::Type` are paths, not keywords.
        let is_keyword = |peek: bool| peek && !input.peek2(syn::Token![::]);
        let changed = is_keyword(input.peek(keyword::changed))
            .then(|| input.parse::<keyword::changed>())
            .transpose()?;
        let track = is_keyword(input.peek(keyword::track))
            .then(|| input.parse::<keyword::track>())
            .transpose()?;
        let mutable = input.parse::<Option<syn::Token![mut]>>()?;
        let ty = input.parse()?;

        if let Some(changed) = &changed {
            if let Some(mutable) = &mutable {
                return Err(syn::Error::new(
                    mutable.span,
                    "`changed` components are only read: write `changed A` (other components of \
                     the list can be `mut`)",
                ));
            }
            if optional.is_some() {
                return Err(syn::Error::new(
                    changed.span,
                    "a `changed` component cannot be optional",
                ));
            }
        }
        if let Some(track) = &track
            && mutable.is_none()
        {
            return Err(syn::Error::new(
                track.span,
                "`track` is for written components: write `track mut A`",
            ));
        }

        Ok(Self {
            ty,
            mutable: mutable.is_some(),
            optional: optional.is_some(),
            tracked: track.is_some(),
            changed: changed.map(|changed| changed.span),
        })
    }
}
