//! Typed host bindings for the `Comments` service.
//! Generated from crates/opencode-plugin-spec/contract.json by `cargo run -p opencode-plugin-spec -- --write`. Do not edit.

#![forbid(unsafe_code)]
#![allow(dead_code, unused_imports, clippy::too_many_arguments)]

use std::collections::BTreeMap;
use std::rc::Rc;

use opencode_plugin_spec as spec;
use rune_psychoscript::bridge::{HostCtx, Key, Val};
use rune_psychoscript::{Data, JsResult};

use crate::bindings::{
    Bytes, EncodeVal, Encoded, HostHandle, RecordWithRaw, TypedCompleter, arg_enum, arg_opt_enum,
    arg_opt_record, arg_opt_record_with_raw, arg_opt_str_vec, arg_opt_val, arg_record_vec,
    arg_record_with_raw, arg_rest_vals, check_method_half, check_service_half,
};
use crate::generated::records;
use crate::js::{
    arg_bool, arg_bytes, arg_decode, arg_f64, arg_i64, arg_opt_bool, arg_opt_bytes,
    arg_opt_f64, arg_opt_i64, arg_opt_str, arg_opt_u64, arg_str, arg_str_vec, arg_u64,
    arg_val, async_method, method,
};

pub const SERVICE: &str = "Comments";
pub const HALVES: &[spec::Half] = &[spec::Half::Window];
pub const SIGNALS: &[&str] = &["Changed"];
/// Methods opted out with `"rust": false` in `contract.json` (registered manually alongside [`register`]).
pub const HANDWRITTEN: &[&str] = &["ReviewLocalContext", "ReviewLocalSelection", "ReviewLocalDrafts", "ReviewPromotions", "ReviewPromoteAsync", "ReviewLocalList", "ReviewForgePrepareAsync", "ReviewForgeProject", "ReviewContext", "ReviewSelect", "ReviewList", "ReviewAdd", "ReviewAddAsync", "ReviewPublication", "ReviewPublicationSavedAsync", "ReviewBatchAsync", "ReviewAction"];
pub const KEY_REVIEW_BOOKMARK: Key = Key::new("ReviewBookmark");
pub const KEY_REVIEW_PATH_HASH: Key = Key::new("ReviewPathHash");
pub const KEY_REVIEW_DRAFTS_ASYNC: Key = Key::new("ReviewDraftsAsync");
pub const KEY_REVIEW_LOCAL_CONTEXT: Key = Key::new("ReviewLocalContext");
pub const KEY_REVIEW_LOCAL_SELECTION: Key = Key::new("ReviewLocalSelection");
pub const KEY_REVIEW_LOCAL_VERSION: Key = Key::new("ReviewLocalVersion");
pub const KEY_REVIEW_LOCAL_DRAFTS: Key = Key::new("ReviewLocalDrafts");
pub const KEY_REVIEW_PROMOTIONS: Key = Key::new("ReviewPromotions");
pub const KEY_REVIEW_PROMOTE_ASYNC: Key = Key::new("ReviewPromoteAsync");
pub const KEY_REVIEW_LOCAL_LIST: Key = Key::new("ReviewLocalList");
pub const KEY_REVIEW_FORGE_PREPARE_ASYNC: Key = Key::new("ReviewForgePrepareAsync");
pub const KEY_REVIEW_FORGE_PROJECT: Key = Key::new("ReviewForgeProject");
pub const KEY_REVIEW_CONTEXT: Key = Key::new("ReviewContext");
pub const KEY_REVIEW_SELECT: Key = Key::new("ReviewSelect");
pub const KEY_REVIEW_LIST: Key = Key::new("ReviewList");
pub const KEY_REVIEW_ADD: Key = Key::new("ReviewAdd");
pub const KEY_REVIEW_ADD_ASYNC: Key = Key::new("ReviewAddAsync");
pub const KEY_REVIEW_PUBLICATION: Key = Key::new("ReviewPublication");
pub const KEY_REVIEW_PUBLICATION_SAVED_ASYNC: Key = Key::new("ReviewPublicationSavedAsync");
pub const KEY_REVIEW_BATCH_ASYNC: Key = Key::new("ReviewBatchAsync");
pub const KEY_REVIEW_ACTION: Key = Key::new("ReviewAction");
pub const KEY_LIST: Key = Key::new("List");
pub const KEY_ADD: Key = Key::new("Add");
pub const KEY_UPDATE: Key = Key::new("Update");
pub const KEY_REMOVE: Key = Key::new("Remove");
pub const KEY_FOCUSED: Key = Key::new("Focused");
pub const KEY_SET_FOCUSED: Key = Key::new("SetFocused");

/// Typed host implementation trait for `Comments`.
pub trait Service: 'static {
    /// Only change-request may read the current request viewport or the return bookmark for the displayed chat, encoded as JSON.
    fn review_bookmark(&self, ctx: &mut HostCtx<'_>, session_id: Option<String>) -> JsResult<Option<String>>;
    /// Only the bundled `change-request` plugin may call this method. Returns the GitLab discussion line-code prefix for a UTF-8 repository path.
    fn review_path_hash(&self, ctx: &mut HostCtx<'_>, path: String) -> JsResult<Encoded<String>>;
    /// Only change-request may read its private collection for the active server, canonical request URL and provider account ID. Pass the exact previous text and replacement JSON to compare and save atomically. Returns saved after durable commit, or the current text on read or conflict. Empty text denotes an absent row.
    fn review_drafts_async(&self, ctx: &mut HostCtx<'_>, url: String, account_id: String, expected: Option<String>, value: Option<String>, done: TypedCompleter<String>) -> JsResult<()>;
    /// Invalidates local thread projections when the review store changes. Combine with the active diff version.
    fn review_local_version(&self, ctx: &mut HostCtx<'_>, session_id: String) -> JsResult<f64>;
    /// Lists draft comments on the active session, optionally filtered to `file`.
    fn list(&self, ctx: &mut HostCtx<'_>, file: Option<String>) -> JsResult<Encoded<Vec<spec::DraftComment>>>;
    /// Adds a draft line comment on the active session and attaches its card to the composer, returning its id.
    fn add(&self, ctx: &mut HostCtx<'_>, spec: spec::DraftCommentSpec) -> JsResult<Option<String>>;
    /// Updates the text of draft comment `id` on the active session.
    fn update(&self, ctx: &mut HostCtx<'_>, id: String, comment: String) -> JsResult<bool>;
    /// Removes draft comment `id` from the active session and its composer card.
    fn remove(&self, ctx: &mut HostCtx<'_>, id: String) -> JsResult<bool>;
    /// Returns the focused or active comment ID in the active session. It can identify a draft or a durable local review comment. Use `ReviewLocalList` to look up a durable ID and `ReviewAction` to act on it.
    fn focused(&self, ctx: &mut HostCtx<'_>) -> JsResult<Option<String>>;
    /// Focuses and reveals draft comment `id` (or clears focus when `null | undefined`).
    fn set_focused(&self, ctx: &mut HostCtx<'_>, id: Option<String>) -> JsResult<()>;
}

/// Registers the contract-bound `Comments` methods on `obj` using static keys after checking `half`.
/// Handwritten opt-outs (attach separately): "ReviewLocalContext", "ReviewLocalSelection", "ReviewLocalDrafts", "ReviewPromotions", "ReviewPromoteAsync", "ReviewLocalList", "ReviewForgePrepareAsync", "ReviewForgeProject", "ReviewContext", "ReviewSelect", "ReviewList", "ReviewAdd", "ReviewAddAsync", "ReviewPublication", "ReviewPublicationSavedAsync", "ReviewBatchAsync", "ReviewAction".
pub fn register<S: Service>(ctx: &mut HostCtx<'_>, obj: Val, half: spec::Half, svc: Rc<S>) -> JsResult<()> {
    check_service_half(SERVICE, HALVES, half)?;
    let svc_0 = Rc::clone(&svc);
    method(ctx, obj, KEY_REVIEW_BOOKMARK.as_str(), move |ctx, args| {
        let p0 = arg_opt_str(ctx, args, 0)?;
        Ok(svc_0.review_bookmark(ctx, p0)?.encode_val(ctx))
    });
    let svc_1 = Rc::clone(&svc);
    method(ctx, obj, KEY_REVIEW_PATH_HASH.as_str(), move |ctx, args| {
        let p0 = arg_str(ctx, args, 0)?;
        Ok(svc_1.review_path_hash(ctx, p0)?.into_val(ctx))
    });
    let svc_2 = Rc::clone(&svc);
    async_method(ctx, obj, KEY_REVIEW_DRAFTS_ASYNC.as_str(), move |ctx, args, done| {
        let p0 = arg_str(ctx, args, 0)?;
        let p1 = arg_str(ctx, args, 1)?;
        let p2 = arg_opt_str(ctx, args, 2)?;
        let p3 = arg_opt_str(ctx, args, 3)?;
        svc_2.review_drafts_async(ctx, p0, p1, p2, p3, TypedCompleter::new(done))
    })?;
    let svc_3 = Rc::clone(&svc);
    method(ctx, obj, KEY_REVIEW_LOCAL_VERSION.as_str(), move |ctx, args| {
        let p0 = arg_str(ctx, args, 0)?;
        Ok(svc_3.review_local_version(ctx, p0)?.encode_val(ctx))
    });
    let svc_4 = Rc::clone(&svc);
    method(ctx, obj, KEY_LIST.as_str(), move |ctx, args| {
        let p0 = arg_opt_str(ctx, args, 0)?;
        Ok(svc_4.list(ctx, p0)?.into_val(ctx))
    });
    let svc_5 = Rc::clone(&svc);
    method(ctx, obj, KEY_ADD.as_str(), move |ctx, args| {
        let p0 = arg_decode::<spec::DraftCommentSpec>(ctx, args, 0, "DraftCommentSpec")?;
        Ok(svc_5.add(ctx, p0)?.encode_val(ctx))
    });
    let svc_6 = Rc::clone(&svc);
    method(ctx, obj, KEY_UPDATE.as_str(), move |ctx, args| {
        let p0 = arg_str(ctx, args, 0)?;
        let p1 = arg_str(ctx, args, 1)?;
        Ok(svc_6.update(ctx, p0, p1)?.encode_val(ctx))
    });
    let svc_7 = Rc::clone(&svc);
    method(ctx, obj, KEY_REMOVE.as_str(), move |ctx, args| {
        let p0 = arg_str(ctx, args, 0)?;
        Ok(svc_7.remove(ctx, p0)?.encode_val(ctx))
    });
    let svc_8 = Rc::clone(&svc);
    method(ctx, obj, KEY_FOCUSED.as_str(), move |ctx, _args| {
        Ok(svc_8.focused(ctx)?.encode_val(ctx))
    });
    method(ctx, obj, KEY_SET_FOCUSED.as_str(), move |ctx, args| {
        let p0 = arg_opt_str(ctx, args, 0)?;
        Ok(svc.set_focused(ctx, p0)?.encode_val(ctx))
    });
    Ok(())
}
