//! Typed Rust exports for Clave guests.
use proc_macro::TokenStream;
use quote::{format_ident, quote};
use syn::{FnArg, ItemFn, Pat, ext::IdentExt, parse_macro_input};

// r[impl wasm.call]
#[proc_macro_attribute]
pub fn export(attr: TokenStream, item: TokenStream) -> TokenStream {
    let function = parse_macro_input!(item as ItemFn);
    let sig = &function.sig;
    let name = &sig.ident;
    let export_name = name.unraw().to_string();
    let fail = |message| {
        syn::Error::new_spanned(sig, message)
            .into_compile_error()
            .into()
    };
    if !attr.is_empty() {
        return fail("#[clave::export] takes no options");
    }
    if sig.asyncness.is_some()
        || sig.unsafety.is_some()
        || !sig.generics.params.is_empty()
        || sig.variadic.is_some()
    {
        return fail("expected a safe, synchronous, non-generic function");
    }
    if export_name == "memory" || export_name.starts_with("__clave_") {
        return fail("this export name is reserved by the Clave ABI");
    }

    let mut bindings = Vec::new();
    let mut conversions = Vec::new();
    for (index, arg) in sig.inputs.iter().enumerate() {
        let FnArg::Typed(arg) = arg else {
            return fail("expected a free function");
        };
        let binding = format_ident!("arg_{index}");
        let label = match arg.pat.as_ref() {
            Pat::Ident(pat) => pat.ident.unraw().to_string(),
            _ => format!("parameter {}", index + 1),
        };
        let position = index + 1;
        bindings.push(binding.clone());
        conversions.push(quote!(::clave::guest::argument(#binding, #position, #label)?));
    }
    let count = bindings.len();
    let wrapper = format_ident!("__clave_entry_{}", name.unraw());
    quote! {
        #function
        const _: fn(&[::clave::Value]) -> ::core::result::Result<::clave::Value, ::clave::Error> = {
            fn convert(args: &[::clave::Value]) -> ::core::result::Result<::clave::Value, ::clave::Error> {
                let [#(#bindings),*] = args else {
                    return ::core::result::Result::Err(::std::format!("expected {} arguments, got {}", #count, args.len()));
                };
                ::clave::IntoValue::into_value(self::#name(#(#conversions),*))
            }
            #[cfg(target_arch = "wasm32")]
            #[unsafe(export_name = #export_name)]
            unsafe extern "C" fn #wrapper(ptr: u32, len: u32) -> u64 {
                unsafe { ::clave::guest::invoke(ptr, len, convert) }
            }
            convert
        };
    }
    .into()
}
