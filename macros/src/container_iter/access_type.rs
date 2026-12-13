/// One entry of a component list: `A`, `mut A`, `?A` or `?mut A`.
pub struct AccessType {
    pub ty: syn::Type,
    /// `mut`: written.
    pub mutable: bool,
    /// `?`: the view also covers object types without this component.
    pub optional: bool,
}

impl syn::parse::Parse for AccessType {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let optional = input.parse::<Option<syn::Token![?]>>()?.is_some();
        let mutable = input.parse::<Option<syn::Token![mut]>>()?.is_some();
        let ty = input.parse()?;
        Ok(Self {
            ty,
            mutable,
            optional,
        })
    }
}
