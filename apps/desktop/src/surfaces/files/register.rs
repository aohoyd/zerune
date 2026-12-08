use super::{App, FILES, Feature, KernelBuilder, poll_reply_links};
#[cfg(not(target_arch = "wasm32"))]
use super::{local_watch, watch_idle};

/// Kernel feature registration for the Files panel engine.
pub struct FilesFeature;

impl Feature<App> for FilesFeature {
    fn id(&self) -> &'static str {
        "feature.files"
    }

    fn register(&self, builder: &mut KernelBuilder<App>) {
        builder.register_slot(&FILES);
        #[cfg(not(target_arch = "wasm32"))]
        { local_watch::register(builder); watch_idle::register(builder); }
        builder.add_setup("files.waker", |s, w| s.kernel.slots.get_mut(&FILES).set_waker(w));
        // Precaution: reads `active_session_id()`, which `jobs.poll` closures may mutate.
        builder
            .schedule(crate::tick::stage::INGEST_PAGES, "files.reply_links", |s, _, tx| {
                poll_reply_links(s, tx)
            })
            .after("jobs.poll");
        // Known/precaution: `files.poll` (`finish_file_link`) can open a side tab mutating
        // `panels::SIDE`, while `review.poll` reads `side_open()` (`should_refresh_on_poll`).
        builder
            .schedule(crate::tick::stage::REACT_PANELS, "files.poll", |s, _, tx| {
                crate::plugin_host::native::files::poll(s, tx)
            })
            .after("review.poll");
    }
}
