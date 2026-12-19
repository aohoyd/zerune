use super::{Fill, Inputs, ProjectHost, Session, Transcript, next_heights_generation, span};
use std::ops::Range;

pub(super) fn refresh(k: &mut Session, host: &ProjectHost<'_>, t: &Transcript, inp: &Inputs<'_>, structure_dirty: &mut bool) -> bool {
    // Summaries can land after the next prompt. Locate the affected spans by
    // message ID without rescanning or invalidating the rest of the transcript.
    let answers = host.answers.map(|a| a.stamp());
    let answers_changed = k.answers != answers;
    if answers_changed {
        k.answers = answers;
        k.fill = Fill::Idle;
        for sp in &mut k.spans {
            if sp.out.answer_stamp != stamp(host, t, &sp.range) {
                sp.out = span::project_with(host, t, inp, sp.range.clone(), false);
                k.heights_generation = next_heights_generation();
                *structure_dirty = true;
            }
        }
    }
    answers_changed
}

pub(in crate::timeline) fn stamp(host: &super::ProjectHost<'_>, t: &Transcript, range: &Range<usize>) -> u64 {
    use std::hash::{Hash, Hasher};
    let Some(answers) = host.answers else { return 0 };
    let mut h = super::hasher();
    answers.visit(&mut |id, counts| {
        if t.hot_index_of(id).is_some_and(|i| range.contains(&i)) {
            (id, counts).hash(&mut h);
        }
    });
    h.finish()
}
