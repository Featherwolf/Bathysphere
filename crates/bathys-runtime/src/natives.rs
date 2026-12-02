// SPDX-License-Identifier: MIT
//! The `native` object handed to `prelude.js`: line output, UTF-8, base64 and URL primitives.
//!
//! Only the prelude's `install` sees this object; plugin code never can. Every JavaScript string
//! is read through [`with_wtf8`], which takes QuickJS's own UTF-8 rendering (lone surrogates kept
//! as WTF-8) so that the conversion to Rust is lossless until the caller decides how to repair it.
//!
//! Buffers the natives build on the Rust side live outside the QuickJS heap limit, in the same
//! linear memory. They are all reserved fallibly ([`crate::alloc::OutOfMemory`]); a failure goes
//! through [`oom`] to the runtime's out-of-memory exit instead of aborting the instance.

use std::cell::RefCell;
use std::rc::Rc;

use rquickjs::function::Opt;
use rquickjs::{qjs, Array, Ctx, Exception, Function, Object, TypedArray, Value};

use crate::alloc::{try_vec, LimitedAllocator, OutOfMemory};
use crate::engine::Output;
use crate::text::TextError;
use crate::{text, urls, wire};

/// Run `f` over the WTF-8 bytes of a JavaScript string (no copy beyond QuickJS's own).
pub fn with_wtf8<'js, R>(ctx: &Ctx<'js>, s: &rquickjs::String<'js>, f: impl FnOnce(&[u8]) -> R) -> rquickjs::Result<R> {
    let raw_ctx = ctx.as_raw().as_ptr();
    let mut len: usize = 0;
    // SAFETY: `raw_ctx` is the live context; `s` is a live string value of it. The returned
    // buffer stays valid until `JS_FreeCString`, and `len` is its length in bytes.
    let ptr = unsafe { qjs::JS_ToCStringLen(raw_ctx, &mut len, s.as_raw()) };
    if ptr.is_null() {
        // An exception (out of memory) is pending in the context.
        return Err(rquickjs::Error::Exception);
    }
    // SAFETY: see above.
    let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) };
    let r = f(bytes);
    // SAFETY: `ptr` came from JS_ToCStringLen on this context and is freed exactly once.
    unsafe { qjs::JS_FreeCString(raw_ctx, ptr) };
    Ok(r)
}

/// A JavaScript string as a Rust `String`, lone surrogates replaced with U+FFFD. The copy is
/// allocated fallibly ([`oom`] when it cannot be).
pub fn lossy<'js>(ctx: &Ctx<'js>, s: &rquickjs::String<'js>) -> rquickjs::Result<String> {
    with_wtf8(ctx, s, wire::try_utf8_lossy)?.map_err(|e| oom(ctx, e))
}

/// The out-of-memory path for a native's buffer: latch the allocator's out-of-memory flag (the
/// event loop then ends the runtime with its out-of-memory exit, whatever JavaScript does with
/// the error) and throw.
pub fn oom(ctx: &Ctx<'_>, e: OutOfMemory) -> rquickjs::Error {
    LimitedAllocator::refuse_native(e.0);
    Exception::throw_internal(ctx, "out of memory")
}

/// Throw an `Error` whose `name` is `name` (`InvalidCharacterError` and friends; the runtime has
/// no `DOMException`).
pub fn throw_named(ctx: &Ctx<'_>, name: &str, message: &str) -> rquickjs::Error {
    match Exception::from_message(ctx.clone(), message) {
        Ok(e) => match e.as_object().set("name", name) {
            Ok(()) => e.throw(),
            Err(err) => err,
        },
        Err(err) => err,
    }
}

fn components_array<'js>(ctx: &Ctx<'js>, url: &url::Url) -> rquickjs::Result<Value<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (i, c) in urls::components(url).iter().enumerate() {
        arr.set(i, c.as_ref())?;
    }
    Ok(arr.into_value())
}

/// Build the `native` object.
pub fn build<'js>(ctx: &Ctx<'js>, out: &Rc<RefCell<Output>>) -> rquickjs::Result<Object<'js>> {
    let native = Object::new(ctx.clone())?;

    let o = out.clone();
    native.set(
        "write",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, line: rquickjs::String<'js>| -> rquickjs::Result<f64> {
            let r = with_wtf8(&ctx, &line, |b| o.borrow_mut().push_json(b))?;
            Ok(match r {
                Ok(()) => 0.0,
                Err(wire::LineRefused::TooLong(n)) => n as f64,
                Err(wire::LineRefused::Control) => -1.0,
                Err(wire::LineRefused::TooDeep(_)) => -2.0,
            })
        })?,
    )?;

    let o = out.clone();
    native.set(
        "log",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  level: rquickjs::String<'js>,
                  msg: rquickjs::String<'js>,
                  total: f64,
                  cut: bool|
                  -> rquickjs::Result<()> {
                let level = lossy(&ctx, &level)?;
                let total = if total.is_finite() && total >= 0.0 { total as usize } else { 0 };
                with_wtf8(&ctx, &msg, |b| o.borrow_mut().push_log(&level, b, total, cut))
            },
        )?,
    )?;

    native.set(
        "jsonDepthOk",
        Function::new(ctx.clone(), |ctx: Ctx<'js>, s: rquickjs::String<'js>, max: f64| -> rquickjs::Result<bool> {
            let max = if max.is_finite() && max >= 0.0 { max as usize } else { 0 };
            with_wtf8(&ctx, &s, |b| wire::json_depth_ok(b, max))
        })?,
    )?;

    native.set(
        "utf8Encode",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, s: rquickjs::String<'js>| -> rquickjs::Result<TypedArray<'js, u8>> {
                // The scratch buffer lives outside the QuickJS heap limit: allocate it fallibly, so
                // a huge string ends in the out-of-memory exit instead of an allocation abort (a
                // trap). The result is a copy in the QuickJS heap (`new_copy`, counted against the
                // limit); `TypedArray::new` would adopt the Vec itself, uncounted, and let a plugin
                // hold any number of such buffers outside its heap limit.
                let bytes = with_wtf8(&ctx, &s, |b| {
                    let mut v = try_vec(b.len())?;
                    wire::try_push_utf8_lossy(&mut v, b).map(|()| v)
                })?;
                match bytes {
                    Ok(bytes) => TypedArray::new_copy(ctx, &bytes),
                    Err(e) => Err(oom(&ctx, e)),
                }
            },
        )?,
    )?;

    native.set(
        "utf8Decode",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, bytes: TypedArray<'js, u8>, fatal: bool, stream: bool| -> rquickjs::Result<Value<'js>> {
                let input = bytes.as_bytes().unwrap_or(&[]);
                match text::decode_utf8(input, fatal, stream) {
                    Ok((s, used)) => {
                        let arr = Array::new(ctx.clone())?;
                        arr.set(0, s)?;
                        arr.set(1, used as f64)?;
                        Ok(arr.into_value())
                    }
                    Err(TextError::Invalid) => {
                        Err(Exception::throw_type(&ctx, "TextDecoder.decode: the encoded data is not valid UTF-8"))
                    }
                    Err(TextError::OutOfMemory(e)) => Err(oom(&ctx, e)),
                }
            },
        )?,
    )?;

    native.set(
        "btoa",
        Function::new(ctx.clone(), |ctx: Ctx<'js>, s: rquickjs::String<'js>| -> rquickjs::Result<String> {
            match with_wtf8(&ctx, &s, text::btoa)? {
                Ok(encoded) => Ok(encoded),
                Err(TextError::Invalid) => Err(throw_named(
                    &ctx,
                    "InvalidCharacterError",
                    "btoa: the string contains characters outside of the Latin-1 range",
                )),
                Err(TextError::OutOfMemory(e)) => Err(oom(&ctx, e)),
            }
        })?,
    )?;

    native.set(
        "atob",
        Function::new(ctx.clone(), |ctx: Ctx<'js>, s: rquickjs::String<'js>| -> rquickjs::Result<String> {
            match with_wtf8(&ctx, &s, text::atob)? {
                Ok(decoded) => Ok(decoded),
                Err(TextError::Invalid) => {
                    Err(throw_named(&ctx, "InvalidCharacterError", "atob: the string is not correctly encoded base64"))
                }
                Err(TextError::OutOfMemory(e)) => Err(oom(&ctx, e)),
            }
        })?,
    )?;

    native.set(
        "urlParse",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>,
             input: rquickjs::String<'js>,
             base: Opt<rquickjs::String<'js>>|
             -> rquickjs::Result<Value<'js>> {
                let input = lossy(&ctx, &input)?;
                let base = match base.0 {
                    Some(b) => Some(lossy(&ctx, &b)?),
                    None => None,
                };
                urls::ensure_url_headroom(input.len().saturating_add(base.as_ref().map_or(0, String::len)))
                    .map_err(|e| oom(&ctx, e))?;
                match urls::parse(&input, base.as_deref()) {
                    Some(url) => components_array(&ctx, &url),
                    None => Ok(Value::new_null(ctx)),
                }
            },
        )?,
    )?;

    native.set(
        "urlSet",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>,
             href: rquickjs::String<'js>,
             name: rquickjs::String<'js>,
             value: rquickjs::String<'js>|
             -> rquickjs::Result<Value<'js>> {
                let href = lossy(&ctx, &href)?;
                let name = lossy(&ctx, &name)?;
                let value = lossy(&ctx, &value)?;
                urls::ensure_url_headroom(href.len().saturating_add(value.len())).map_err(|e| oom(&ctx, e))?;
                match urls::set(&href, &name, &value) {
                    Ok(url) => components_array(&ctx, &url),
                    Err(msg) => Err(Exception::throw_type(&ctx, &msg)),
                }
            },
        )?,
    )?;

    native.set(
        "formParse",
        Function::new(ctx.clone(), |ctx: Ctx<'js>, s: rquickjs::String<'js>| -> rquickjs::Result<Array<'js>> {
            let s = lossy(&ctx, &s)?;
            urls::ensure_url_headroom(s.len()).map_err(|e| oom(&ctx, e))?;
            let arr = Array::new(ctx.clone())?;
            for (i, (k, v)) in urls::form_parse(&s).enumerate() {
                arr.set(2 * i, k.as_ref())?;
                arr.set(2 * i + 1, v.as_ref())?;
            }
            Ok(arr)
        })?,
    )?;

    native.set(
        "formSerialize",
        Function::new(ctx.clone(), |ctx: Ctx<'js>, flat: Array<'js>| -> rquickjs::Result<String> {
            let mut strings: Vec<String> = try_vec(flat.len()).map_err(|e| oom(&ctx, e))?;
            for v in flat.iter::<rquickjs::String<'js>>() {
                strings.push(lossy(&ctx, &v?)?);
            }
            urls::form_serialize(strings.chunks_exact(2).map(|p| (p[0].as_str(), p[1].as_str())))
                .map_err(|e| oom(&ctx, e))
        })?,
    )?;

    Ok(native)
}
