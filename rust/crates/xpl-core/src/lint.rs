//! Port of `packages/core/src/lint.ts`.
//!
//! `xpl lint`: deterministic checks of the text a reader sees in an explainer. They apply the plain-language and
//! structure rules of the skill (reference/writing.md), after Orwell and ASD-STE100: a summary first, plain titles,
//! short summaries, notes and paragraphs, short sentences in the active voice that name their subject, no "we", no
//! words of the tool in a tour, no marketing or wordy phrases, no absolute claims without evidence, say it once,
//! top-down order.
//!
//! The text checks read the explainer only (no index): titles (the explainer's, the tours', the views', the
//! `### heading` line of a tour note, group and concept labels), tour summaries, tour notes, flow and sequence
//! step labels and summaries, and the summaries and details of nodes, edges and concepts. Placeholder checks
//! walk every authored string, including frame and transition labels, audience and technology. Code spans (`...`) are
//! left out of the word checks, so a backticked identifier never counts as a long word, a filler word or an
//! absolute. Every finding names the element, the field, a short quote and a fix.
//!
//! Markdown fields and plain fields follow the viewer: it renders markdown in a tour `summary`, a step `note` (and
//! its `### title` line) and a `detail`, and inline markdown (code spans, bold, emphasis) in the `summary` of
//! elements and steps. Titles and labels are plain text, where `**`, `__`, `# ` or `[text](link)` would show as-is
//! (`markdown-in-plain`). A summary is one or two sentences next to the code: a `# heading` there shows as-is and a
//! link leads away from the code (`markdown-in-summary`).
//!
//! Order checks look at each tour as a whole: the first step shows the big picture (not a test, a concept alone or
//! an edge case), a small map is covered by the steps, and a tour has at most `LINT_LIMITS.tour_steps` steps.
//! Structure checks look at the explainer as a whole: every view is on a tour step or opened by a box, there are few
//! concepts, and no tour copies a note of another.
//!
//! Reader checks look at what the viewer will show: a step it has to title itself (`untitled-step`), changed files
//! no step shows the code of (`change-not-shown`), more far-apart places of a step in one file than a slide has
//! panes for (`far-ranges`), a talk note set in small type (`long-talk-note`), maps too big or too crowded for a
//! picture (`big-map`, `crowded-map`), sequences with too many lifelines (`many-participants`), flows with too many
//! steps (`long-flow`), and a system map with no visible arrows (`system-map-no-edges`). Map counts need the index:
//! pass an `ExplainerModel` to get them (`xpl lint` does when there is an index).
//!
//! The rules are meant not to fight: example values in code spans are not code names, an absolute word next to its
//! evidence (anchors) passes, box names match by word stems, and a hint names the limit a fix could trip.
//!
//! A `TODO` left in any of these texts (or in a view's `scope.question`, which the viewer shows under its title) is
//! the one error-level finding (`todo-left`): `xpl draft` fills every text a person must write with `TODO: ...`.
//!
//! The thresholds and the word lists live here, in one place (`LINT_LIMITS`, `FILLER_WORDS`, `ABSOLUTE_WORDS`,
//! `TOOL_WORDS`).
//!
//! ## How the port reads text (Rust only)
//!
//! The explainer is JSON nothing has checked (`xpl lint` runs before `validate`), read with JavaScript's rules as
//! in the TypeScript (`list`, `str`, `record`). Text is worked on in byte offsets of UTF-8; a number that reaches
//! output (a quote's cut, a length in a message) is counted in UTF-16 units, as in JavaScript. Where the TypeScript
//! blanks a part of a text with spaces "of the same length" so that indexes still point into the text, the port
//! writes as many spaces as the part has bytes: the indexes stay valid in each implementation, and no check counts
//! the spaces.
//!
//! The regular expressions follow JavaScript's (PORTING.md, Decisions 5): `\s` is JavaScript's, `\d`, `\w` and
//! `\b` are ASCII, and a pattern with `/i` but no `/u` folds ASCII letters only (`(?i-u:...)` around its words).
//! Look-behind, look-ahead and back-references are checked by hand next to a `regex` pattern, without
//! `fancy-regex`: each place says how. The two patterns the review measured as cubic (the code span and the link,
//! finding C5) are a scanner and a `regex` pattern here, with the same matches.
//!
//! `lint_explainer` returns `Result`: `Err` is what the TypeScript throws, which is what the functions of other
//! modules it calls throw (`code_focus` and the live checks on a guide whose groups loop or whose change record is
//! malformed), and the `TypeError` of a text that holds lint's own placeholder characters (U+E000, a number,
//! U+E001) for a code span that is not there.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use indexmap::{IndexMap, IndexSet};
use regex::Regex;
use serde::ser::SerializeMap;
use serde::{Serialize, Serializer};
use serde_json::Value;

use crate::anchors::{collect_anchors, is_base_anchor};
use crate::focus::{code_focus, FocusOptions};
use crate::graph::{derive_graph, DeriveOptions, DerivedEdge};
use crate::ids::{parse_id, ParsedId};
use crate::index_model::is_test_file;
use crate::live::{
    design_files, design_step_id, is_design_box, lift_change, live_summary, unassigned_files,
    DESIGN_VIEW_ID, LIVE_TOUR_ID,
};
use crate::model::ExplainerModel;
use crate::schema::Explainer;
use crate::string_enum;
use crate::util::{
    arr, cmp, js_entries, js_number_to_string, js_string, js_trim, js_trim_end, js_trim_start,
    js_truthy, utf16_len, utf16_slice, JsonMap,
};
use crate::Error;

fn plural(n: usize, one: &str, many: Option<&str>) -> String {
    if n == 1 {
        format!("{n} {one}")
    } else {
        match many {
            Some(many) => format!("{n} {many}"),
            None => format!("{n} {one}s"),
        }
    }
}

string_enum! {
    /// One rule of `xpl lint`.
    pub enum LintRule {
        TodoLeft = "todo-left",
        TourSummary = "tour-summary",
        TourFirstStep = "tour-first-step",
        TourCoversMap = "tour-covers-map",
        TourLength = "tour-length",
        TourEnds = "tour-ends",
        UnusedView = "unused-view",
        ManyConcepts = "many-concepts",
        DuplicateStep = "duplicate-step",
        NoteHeading = "note-heading",
        ConnectorStart = "connector-start",
        CodeTitle = "code-title",
        PlaceholderTitle = "placeholder-title",
        LongTitle = "long-title",
        LongSentence = "long-sentence",
        LongAverage = "long-average",
        BareIt = "bare-it",
        AbstractSubject = "abstract-subject",
        FillerWord = "filler-word",
        PassiveVoice = "passive-voice",
        WeVoice = "we-voice",
        DashChain = "dash-chain",
        ToolWord = "tool-word",
        AbsoluteWord = "absolute-word",
        RepeatsSummary = "repeats-summary",
        LongNote = "long-note",
        LongSummary = "long-summary",
        LongDetail = "long-detail",
        CodeHeavy = "code-heavy",
        FlowLabelCode = "flow-label-code",
        MarkdownInPlain = "markdown-in-plain",
        MarkdownInSummary = "markdown-in-summary",
        UntitledStep = "untitled-step",
        ChangeNotShown = "change-not-shown",
        FarRanges = "far-ranges",
        ManyRanges = "many-ranges",
        ManyDiagrams = "many-diagrams",
        LongTalkNote = "long-talk-note",
        BigMap = "big-map",
        ManyParticipants = "many-participants",
        LongFlow = "long-flow",
        CrowdedMap = "crowded-map",
        SystemMapNoEdges = "system-map-no-edges",
        MapBox = "map-box",
        DesignLevel = "design-level",
        DesignWords = "design-words",
        DesignUnassigned = "design-unassigned",
    }
}

pub const LINT_RULES: &[(LintRule, &str)] = &[
    (LintRule::TodoLeft, "TODO placeholder left in the text"),
    (LintRule::TourSummary, "tour without a summary"),
    (
        LintRule::TourFirstStep,
        "tour that does not start with the big picture",
    ),
    (LintRule::TourCoversMap, "map box the tour never visits"),
    (LintRule::TourLength, "tour with too many steps"),
    (
        LintRule::TourEnds,
        "tour that does not end on the map with where next",
    ),
    (
        LintRule::UnusedView,
        "diagram no tour step shows and no box opens",
    ),
    (LintRule::ManyConcepts, "explainer with too many concepts"),
    (
        LintRule::DuplicateStep,
        "tour step copied from another tour",
    ),
    (LintRule::NoteHeading, "note without a \"### title\" line"),
    (
        LintRule::ConnectorStart,
        "note that opens with \"So\", \"But\", \"And\", \"Also\" or \"Then\"",
    ),
    (LintRule::CodeTitle, "title that looks like code"),
    (LintRule::PlaceholderTitle, "placeholder title"),
    (LintRule::LongTitle, "title over 12 words"),
    (LintRule::LongSentence, "sentence over 25 words"),
    (
        LintRule::LongAverage,
        "field with long sentences on average",
    ),
    (
        LintRule::BareIt,
        "sentence that starts with a bare \"It\", \"This\", \"They\" or \"There is\"",
    ),
    (
        LintRule::AbstractSubject,
        "sentence whose subject is an action, not the code (\"Graph derivation combines\")",
    ),
    (LintRule::FillerWord, "marketing or filler word"),
    (
        LintRule::PassiveVoice,
        "field with passive clauses that hide who acts",
    ),
    (LintRule::WeVoice, "text that says \"we\" or \"our\""),
    (LintRule::DashChain, "sentence with two or more dashes"),
    (
        LintRule::ToolWord,
        "word of the tool (node, edge, anchor, stub)",
    ),
    (LintRule::AbsoluteWord, "absolute word that needs evidence"),
    (LintRule::RepeatsSummary, "note that repeats a summary"),
    (
        LintRule::LongNote,
        "note that is too long to take in at a glance",
    ),
    (
        LintRule::LongSummary,
        "element summary over 2 sentences or 45 words",
    ),
    (LintRule::LongDetail, "detail paragraph over 80 words"),
    (
        LintRule::CodeHeavy,
        "text that leans on code names instead of ideas",
    ),
    (LintRule::FlowLabelCode, "flow step label written as code"),
    (LintRule::MarkdownInPlain, "markdown in a title or label"),
    (LintRule::MarkdownInSummary, "heading or link in a summary"),
    (
        LintRule::UntitledStep,
        "tour step whose title the viewer has to make up",
    ),
    (LintRule::ChangeNotShown, "changed file no tour step shows"),
    (
        LintRule::FarRanges,
        "step with two far-apart ranges in one file",
    ),
    (
        LintRule::ManyRanges,
        "step with no `code` that shows more than 2 ranges",
    ),
    (
        LintRule::ManyDiagrams,
        "tour that uses more diagrams than its budget",
    ),
    (LintRule::LongTalkNote, "talk note set in small type"),
    (LintRule::BigMap, "map with too many boxes for a tour"),
    (
        LintRule::ManyParticipants,
        "sequence with too many participants for a tour",
    ),
    (LintRule::LongFlow, "flow with too many steps for a tour"),
    (LintRule::CrowdedMap, "map with too many arrows"),
    (
        LintRule::SystemMapNoEdges,
        "system map with no visible arrows",
    ),
    (
        LintRule::MapBox,
        "box on a map of summaries with a long label or sentence",
    ),
    (
        LintRule::DesignLevel,
        "live guide whose design level is missing or out of shape",
    ),
    (LintRule::DesignWords, "design level text that names code"),
    (
        LintRule::DesignUnassigned,
        "added source file in no design box",
    ),
];

/// The short name of a rule, for people (`LINT_RULES[rule]`).
pub fn lint_rule_name(rule: LintRule) -> &'static str {
    LINT_RULES
        .iter()
        .find(|(r, _)| *r == rule)
        .map_or("", |(_, name)| name)
}

string_enum! {
    /// `LintFinding.kind`: what the element of a finding is.
    pub enum LintElementKind {
        Explainer = "explainer",
        Tour = "tour",
        TourStep = "tour-step",
        View = "view",
        Step = "step",
        Frame = "frame",
        Node = "node",
        Edge = "edge",
        Concept = "concept",
    }
}

string_enum! {
    /// `LintFinding.severity`: `error` for `todo-left`, the only value.
    pub enum LintSeverity {
        Error = "error",
    }
}

/// One finding. Serialises to TypeScript's object, key for key (see `view_after_field`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LintFinding {
    pub rule: LintRule,
    /// `error` for `todo-left` (text nobody wrote yet); absent for the other rules, which are warnings.
    pub severity: Option<LintSeverity>,
    /// `(explainer)`, a tour id, `tour:x/t1` for a tour step, or a view, step, frame, node, edge or concept id.
    pub element_id: String,
    pub kind: LintElementKind,
    /// For a flow or sequence step: its view. For `tour-covers-map`: the map.
    pub view: Option<String>,
    /// `title`, `summary`, `note`, `note heading`, `label` or `detail`; for the order checks `steps` (the tour as a
    /// whole) or `focus` (what the first step focuses). Nested authored text uses its path (`next[0].label`).
    pub field: String,
    /// A short excerpt of the text the finding is about.
    pub quote: String,
    /// What is wrong.
    pub message: String,
    /// How to fix it.
    pub hint: String,
    /// `tour-covers-map`: the ids of the boxes the tour never visits.
    pub ids: Option<Vec<String>>,
    /// Rust only: TypeScript spreads a place into the finding, and a place that got its `view` after its
    /// `field` (a frame inside a view, the map of `tour-covers-map`) writes `view` after `field` in the JSON.
    pub view_after_field: bool,
}

impl Serialize for LintFinding {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("rule", &self.rule)?;
        if let Some(severity) = &self.severity {
            map.serialize_entry("severity", severity)?;
        }
        map.serialize_entry("elementId", &self.element_id)?;
        map.serialize_entry("kind", &self.kind)?;
        if let (Some(view), false) = (&self.view, self.view_after_field) {
            map.serialize_entry("view", view)?;
        }
        map.serialize_entry("field", &self.field)?;
        if let (Some(view), true) = (&self.view, self.view_after_field) {
            map.serialize_entry("view", view)?;
        }
        map.serialize_entry("quote", &self.quote)?;
        map.serialize_entry("message", &self.message)?;
        map.serialize_entry("hint", &self.hint)?;
        if let Some(ids) = &self.ids {
            map.serialize_entry("ids", ids)?;
        }
        map.end()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LintResult {
    pub findings: Vec<LintFinding>,
    /// How many non-empty texts were checked.
    pub checked: i64,
}

/// `LINT_LIMITS`: the thresholds, in one place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LintLimits {
    /// A sentence longer than this many words is a finding.
    pub sentence_words: usize,
    /// A field whose sentences (two or more) average more words than this is a finding.
    pub average_words: usize,
    /// A tour summary of fewer or more sentences than these is a finding: the skill asks for the answer first, then
    /// up to four reasons (a change: the behaviour, the risk and the tests).
    pub summary_min_sentences: usize,
    pub summary_sentences: usize,
    /// Quotes are cut to about this many characters.
    pub quote_chars: usize,
    /// A note sentence repeats a summary sentence when this share of its content words (stop words left out) is in
    /// that summary sentence...
    pub repeat_share: f64,
    /// ...and it has at least this many content words (a shorter one must match the whole summary sentence).
    pub repeat_min_words: usize,
    /// A note body (the text under its `### title`) of more words than this is a finding (the skill: 1-3 sentences).
    pub note_words: usize,
    /// The summary of a node, edge, concept, flow or sequence step says what the thing is for: at most this many
    /// sentences...
    pub element_summary_sentences: usize,
    /// ...and this many words (`long-summary`).
    pub element_summary_words: usize,
    /// A paragraph (or list item) of a `detail` of more words than this is a finding (`long-detail`).
    pub detail_paragraph_words: usize,
    /// A field with at least this many passive clauses is a finding (`passive-voice`); one is often fine, except in
    /// the first sentence of a summary, which is half of it.
    pub passive_clauses: usize,
    /// A box on a map that draws its summary (`boxText: "summary"`, the explain map) takes a label of at most this
    /// many words (the skill: 2-5)...
    pub map_label_words: usize,
    /// ...and a summary of at most this many characters, code marks left out (the skill: about 120; `map-box`).
    pub map_summary_chars: usize,
    /// A title or note heading of more words than this is a finding (`long-title`; the skill asks for about 8).
    pub title_words: usize,
    /// `tour-ends` checks tours of at least this many steps (a short tour may stop where its point is).
    pub tour_ends_steps: usize,
    /// An explainer of more concepts than this is a finding (`many-concepts`; the skill asks for 0-3).
    pub concepts: usize,
    /// `duplicate-step` compares notes of at least this many different content words (a short note may recur).
    pub duplicate_min_words: usize,
    /// Different code names (code spans) a note body may use...
    pub note_code_names: usize,
    /// ...a note on an architecture map (a view with a box that has a `role`): the idea first, the code on the
    /// right...
    pub architecture_code_names: usize,
    /// ...and the tour summary, which a manager reads (the skill: one or two).
    pub summary_code_names: usize,
    /// A tour of more steps than this is a finding (the skill asks for 5-9, up to 12 for a change).
    pub tour_steps: usize,
    /// `tour-covers-map` checks graph views of at most this many boxes (a bigger map is a reference, not a stop).
    pub map_boxes: usize,
    /// The viewer makes a title of a note's first sentence up to this many characters (`MAX_SENTENCE_TITLE`).
    pub title_sentence_chars: usize,
    /// Ranges of one step in one file further apart than this many lines are separate places in that file...
    pub far_range_lines: f64,
    /// ...and a slide shows at most this many places of a file, one pane each (viewer `MAX_PLACES`).
    pub places_per_file: usize,
    /// A tour step holds at most this many code ranges (SKILL.md: "at most 2 code ranges"), derived ones too.
    pub step_ranges: usize,
    /// A tour that follows a path uses at most this many maps and flows or sequences (SKILL.md's budget table).
    pub tour_maps: usize,
    pub tour_paths: usize,
    /// Present sets a note body over this many characters in its smaller caption size (viewer `LONG_NOTE`).
    pub talk_note_chars: usize,
    /// A map a tour shows has at most this many boxes (`big-map`)...
    pub tour_map_boxes: usize,
    /// ...and at most this many arrows per box (`crowded-map`).
    pub edges_per_box: usize,
    /// A sequence a tour shows has at most this many participants (`many-participants`; SKILL.md "3-6").
    pub sequence_participants: usize,
    /// A flow a tour shows has at most this many steps (`long-flow`; SKILL.md "A flow has at most 8 steps").
    pub flow_steps: usize,
    /// The design map of a live guide holds this many boxes (`design-level`; SKILL.md "3-7", 2 for a small change).
    pub design_min_boxes: usize,
    pub design_boxes: usize,
    /// A change that touches this many parts gets a design level (`design-level`).
    pub design_parts: usize,
}

pub const LINT_LIMITS: LintLimits = LintLimits {
    sentence_words: 25,
    average_words: 20,
    summary_min_sentences: 2,
    summary_sentences: 5,
    quote_chars: 72,
    repeat_share: 0.8,
    repeat_min_words: 4,
    note_words: 50,
    element_summary_sentences: 2,
    element_summary_words: 45,
    detail_paragraph_words: 80,
    passive_clauses: 2,
    map_label_words: 5,
    map_summary_chars: 130,
    title_words: 12,
    tour_ends_steps: 5,
    concepts: 5,
    duplicate_min_words: 8,
    note_code_names: 3,
    architecture_code_names: 1,
    summary_code_names: 2,
    tour_steps: 12,
    map_boxes: 10,
    title_sentence_chars: 80,
    far_range_lines: 40.0,
    places_per_file: 3,
    step_ranges: 2,
    tour_maps: 1,
    tour_paths: 1,
    talk_note_chars: 280,
    tour_map_boxes: 8,
    edges_per_box: 2,
    sequence_participants: 6,
    flow_steps: 8,
    design_min_boxes: 2,
    design_boxes: 7,
    design_parts: 2,
};

/// Marketing and filler words, each with what to write instead. Matched as whole words, case-insensitively,
/// outside code spans. A phrase may contain spaces or hyphens.
pub const FILLER_WORDS: &[(&str, &str)] = &[
    ("seamless", "drop it, or say what works without extra steps"),
    (
        "seamlessly",
        "drop it, or say what works without extra steps",
    ),
    ("robust", "say what it copes with (bad input, retries, ...)"),
    ("leverage", "write \"use\""),
    ("leverages", "write \"uses\""),
    ("leveraged", "write \"used\""),
    ("leveraging", "write \"using\""),
    ("utilize", "write \"use\""),
    ("utilizes", "write \"uses\""),
    ("elegant", "drop it"),
    ("elegantly", "drop it"),
    ("powerful", "say what it does"),
    ("simply", "drop it"),
    (
        "just",
        "drop it, or write \"only\" or \"right\" if that is what you mean",
    ),
    ("basically", "drop it"),
    ("essentially", "drop it"),
    ("obviously", "drop it"),
    ("delve", "write \"look at\""),
    ("delve into", "write \"look at\""),
    ("crucial", "say why it matters"),
    ("pivotal", "say why it matters"),
    ("comprehensive", "say what it covers"),
    ("cutting-edge", "drop it"),
    ("state-of-the-art", "drop it"),
    ("best-in-class", "drop it"),
    ("world-class", "drop it"),
    (
        "effortless",
        "drop it, or say what the reader does not have to do",
    ),
    ("effortlessly", "drop it"),
    ("streamline", "write \"simplify\", or say what gets shorter"),
    ("streamlined", "write \"simpler\", or say what got shorter"),
    (
        "streamlines",
        "write \"simplifies\", or say what gets shorter",
    ),
    ("blazing", "give the number, or drop it"),
    ("blazingly", "give the number, or drop it"),
    ("intuitive", "say what makes it easy"),
    ("holistic", "drop it"),
    ("empower", "write \"let\""),
    ("empowers", "write \"lets\""),
    ("supercharge", "say what gets faster"),
    ("game-changer", "drop it"),
    ("plethora", "write \"many\""),
    ("myriad", "write \"many\""),
    ("tapestry", "drop it"),
    ("the realm of", "write \"area\", or name it"),
    ("showcase", "write \"show\""),
    ("showcases", "write \"shows\""),
    ("boasts", "write \"has\""),
    ("facilitate", "write \"help\" or \"let\""),
    ("facilitates", "write \"helps\" or \"lets\""),
    // the verb only: "the test harness" passes (FILLER_ONLY_BEFORE)
    ("harness", "write \"use\""),
    ("under the hood", "write \"inside\", or name the part"),
    ("it's worth noting", "drop it and state the fact"),
    ("it is worth noting", "drop it and state the fact"),
    ("in a nutshell", "drop it"),
    // wordy phrases (Orwell: never use a long word or phrase where a short one will do)
    ("in order to", "write \"to\""),
    ("a number of", "write \"some\", or give the number"),
    ("is able to", "write \"can\""),
    ("are able to", "write \"can\""),
    ("make use of", "write \"use\""),
    ("makes use of", "write \"uses\""),
    ("prior to", "write \"before\""),
    ("due to the fact that", "write \"because\""),
    ("in the event that", "write \"if\""),
    ("with respect to", "write \"about\""),
    ("with regard to", "write \"about\""),
    ("regarding", "write \"about\""),
    ("note that", "drop it and state the fact"),
    ("keep in mind", "drop it and state the fact"),
    ("at this point in time", "write \"now\""),
    ("numerous", "write \"many\""),
    ("utilized", "write \"used\""),
    ("utilizing", "write \"using\""),
    ("commence", "write \"start\""),
    ("commences", "write \"starts\""),
    ("terminate", "write \"end\" or \"stop\""),
    ("terminates", "write \"ends\" or \"stops\""),
    ("obtain", "write \"get\""),
    ("obtains", "write \"gets\""),
    // weak intensifiers
    ("very", "drop it, or give the number"),
    ("really", "drop it"),
    ("actually", "drop it"),
    ("extremely", "drop it, or give the number"),
    ("truly", "drop it"),
    // stale metaphors (Orwell: never use a figure of speech you are used to seeing in print)
    ("heavy lifting", "say what work it does"),
    ("the heart of", "name the part (\"the main loop of\")"),
    ("the brain of", "name the part (\"the part that decides\")"),
    ("at its core", "drop it"),
    ("in essence", "drop it"),
    ("boils down to", "write \"is\" or \"comes to\""),
    ("first-class", "say what it can do"),
    (
        "out of the box",
        "write \"by default\", or \"with no setup\"",
    ),
    ("battle-tested", "say where it has run, or drop it"),
    ("moving parts", "write \"parts\", or name them"),
    ("deep dive", "write \"a closer look\", or \"in detail\""),
    ("bells and whistles", "name the features, or drop it"),
    // tics of machine-written text
    ("ultimately", "drop it"),
    ("notably", "drop it and state the fact"),
    ("importantly", "drop it, or say why it matters"),
    ("nuanced", "say what the cases are"),
    ("the landscape of", "name what you mean"),
    // vague verbs of writing.md 2b ("a verb that says what it does", "keep"); code verbs such as render,
    // dispatch, emit and persist are real API words, so lint leaves them to the writer, and so are "provides" and
    // "supplies" (a React provider, "the app supplies the work"), which read fine in the showcase guides
    ("manages", "say what it does with it"),
    ("manage", "say what it does with it"),
    ("takes care of", "say what it does with it"),
    ("deals with", "say what it does with it"),
    ("preserve", "write \"keep\""),
    ("preserves", "write \"keeps\""),
    ("preserved", "write \"kept\""),
    ("preserving", "write \"keeping\""),
    ("retain", "write \"keep\""),
    ("retains", "write \"keeps\""),
    ("explicitly", "say who chooses (\"you pass ...\")"),
    ("various", "name them, or write \"several\""),
    ("a variety of", "write \"several\", or name them"),
    ("additionally", "write \"also\", or drop it"),
    ("furthermore", "write \"also\", or drop it"),
    ("moreover", "write \"also\", or drop it"),
    ("in other words", "drop it and say it once"),
    ("it is important to", "drop it and state the fact"),
    ("needless to say", "drop it"),
    ("straightforward", "drop it"),
    ("effectively", "drop it"),
    ("robustly", "say what it copes with"),
];

// ─── JavaScript's regular expressions (Rust only) ──────────────────────────────────────────────

/// JavaScript's `\s` as a class of the `regex` crate, whose own `\s` has U+0085 and lacks U+FEFF.
const JS_SPACE: &str = r"[\t\n\x0B\x0C\r \u{A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}]";
/// JavaScript's `\S`.
const JS_NOT_SPACE: &str = r"[^\t\n\x0B\x0C\r \u{A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}]";
/// JavaScript's `.` without the `s` flag: anything but the four line terminators.
const JS_DOT: &str = r"[^\n\r\u{2028}\u{2029}]";

/// A fixed pattern, written as in JavaScript with three substitutions: `\s` and `\S` become JavaScript's, `\b`
/// becomes the ASCII word boundary, and `{dot}` stands for JavaScript's `.`. `\d` and `\w` are not rewritten:
/// the patterns below spell their ASCII classes out.
fn js_re(source: &str) -> Regex {
    let source = source
        .replace(r"\s", JS_SPACE)
        .replace(r"\S", JS_NOT_SPACE)
        .replace(r"\b", r"(?-u:\b)")
        .replace("{dot}", JS_DOT);
    // a pattern of this file that does not compile is a bug of this file, caught by every test
    #[allow(clippy::expect_used)]
    Regex::new(&source).expect("a fixed pattern of lint.rs")
}

/// `\p{L}`.
fn is_letter(c: char) -> bool {
    static LETTER: LazyLock<Regex> = LazyLock::new(|| js_re(r"^\p{L}$"));
    if c.is_ascii() {
        return c.is_ascii_alphabetic();
    }
    let mut buffer = [0u8; 4];
    LETTER.is_match(c.encode_utf8(&mut buffer))
}

/// `\p{N}`: the general categories Nd, Nl and No, which is what `char::is_numeric` tests.
fn is_number(c: char) -> bool {
    c.is_numeric()
}

/// `[\p{L}\p{N}_'-]`: a character that belongs to a word, for the word patterns.
fn wordish(c: char) -> bool {
    c == '_' || c == '\'' || c == '-' || is_letter(c) || is_number(c)
}

/// `[\p{L}\p{N}_]`.
fn letter_digit_or_underscore(c: char) -> bool {
    c == '_' || is_letter(c) || is_number(c)
}

fn is_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn char_before(text: &str, at: usize) -> Option<char> {
    text[..at].chars().next_back()
}

fn char_at(text: &str, at: usize) -> Option<char> {
    text[at..].chars().next()
}

/// The offset of the character after the one at `at` (`at` itself at the end).
fn next_char(text: &str, at: usize) -> usize {
    at + char_at(text, at).map_or(0, char::len_utf8)
}

/// Every match of `re` that JavaScript's `exec` loop finds when the pattern also has a look-behind before it
/// (`before`, given the character before the match) and a look-ahead after it (`after`, given the text after
/// it). Each pattern this is used for matches one length at a given start (literal words), so a failed check
/// moves on to the next start, as the backtracking engine does.
fn matches_between(
    re: &Regex,
    text: &str,
    before: impl Fn(Option<char>) -> bool,
    after: impl Fn(&str) -> bool,
) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos <= text.len() {
        let Some(m) = re.find_at(text, pos) else {
            break;
        };
        if before(char_before(text, m.start())) && after(&text[m.end()..]) {
            out.push((m.start(), m.end()));
            pos = if m.end() > m.start() {
                m.end()
            } else {
                next_char(text, m.end()).max(m.end() + 1)
            };
        } else {
            if m.start() >= text.len() {
                break;
            }
            pos = next_char(text, m.start());
        }
    }
    out
}

/// `(?![\p{L}\p{N}_'-])` after a match.
fn not_wordish_next(rest: &str) -> bool {
    !rest.chars().next().is_some_and(wordish)
}

/// `(?<![\p{L}\p{N}_'-])` before a match.
fn not_wordish_before(c: Option<char>) -> bool {
    !c.is_some_and(wordish)
}

/// `text.split(/\s+/)`: the pieces between runs of white space, with an empty first or last piece when the
/// text starts or ends with white space, and `[""]` for an empty text.
fn split_ws(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut in_space = false;
    for (at, c) in text.char_indices() {
        let space = crate::util::is_js_whitespace(c);
        if space && !in_space {
            out.push(&text[start..at]);
            in_space = true;
        } else if !space && in_space {
            start = at;
            in_space = false;
        }
    }
    if in_space {
        out.push("");
    } else {
        out.push(&text[start..]);
    }
    out
}

/// `text.replace(/\s+/g, " ")`.
fn collapse_ws(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_space = false;
    for c in text.chars() {
        if crate::util::is_js_whitespace(c) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

/// `/\bTODO\b/.test(text)`: `TODO` between ASCII word boundaries.
fn has_todo(text: &str) -> bool {
    static TODO_ASCII: LazyLock<Regex> = LazyLock::new(|| js_re(r"\bTODO\b"));
    text.contains("TODO") && TODO_ASCII.is_match(text)
}

/// `n.toFixed(1)` for a number that is not negative: the nearer of the two neighbours with one decimal, and the
/// larger one when the number is halfway (Rust's `{:.1}` takes the even one: `20.25` is `20.2` there, `20.3` in
/// JavaScript).
fn to_fixed_1(n: f64) -> String {
    // a double halfway between two tenths is a whole number and a quarter or three quarters (`k / 4`, `k` odd);
    // `{:.1}` rounds the others as JavaScript does, from the exact value of the double
    let quarters = n * 4.0;
    if quarters.fract() == 0.0 && quarters % 2.0 == 1.0 {
        return js_fixed_tenths((n * 10.0).floor() + 1.0);
    }
    format!("{n:.1}")
}

fn js_fixed_tenths(tenths: f64) -> String {
    let whole = (tenths / 10.0).floor();
    let digit = tenths - whole * 10.0;
    format!("{}.{}", whole as i64, digit as i64)
}

// ─── Word lists ─────────────────────────────────────────────────────────────────────────────────

/// `FILLER_WORDS[word]`: what to write instead of a filler.
pub fn filler_hint(word: &str) -> Option<&'static str> {
    FILLER_WORDS
        .iter()
        .find(|(w, _)| *w == word)
        .map(|(_, hint)| *hint)
}

/// The words of `in order to` that make it a plain phrase: "in order to a fresh copy".
static IN_ORDER_TO_UNLESS: LazyLock<Regex> = LazyLock::new(|| {
    js_re(
        r"^\s+(?i:a|an|the|each|its|their|this|these|that|those|every|one|your)(?:$|[^\p{L}\p{N}_'-])",
    )
});
static FIRST_CLASS_UNLESS: LazyLock<Regex> = LazyLock::new(|| {
    js_re(r"^[\s-]+(?i:functions?|citizens?|values?|objects?|types?)(?:$|[^\p{L}\p{N}_'-])")
});
static TERMINATE_UNLESS: LazyLock<Regex> = LazyLock::new(|| {
    js_re(
        r"^\s+(?i:(?:[\p{L}'-]+\s+){0,2}(?:process(?:es)?|subprocess(?:es)?|groups?|threads?|workers?|child(?:ren)?|connections?|sessions?|programs?|pods?|containers?|jobs?|tasks?|requests?))(?:$|[^\p{L}\p{N}_'-])",
    )
});
static HARNESS_ONLY_BEFORE: LazyLock<Regex> = LazyLock::new(|| {
    js_re(r"^\s+(?i:the|its|their|this|these|those|a|an|your)(?:$|[^\p{L}\p{N}_'-])")
});

/// `FILLER_UNLESS_BEFORE`: fillers that are plain words before some next words: "in order to a fresh copy",
/// "first-class functions". (The look-ahead at the end of each pattern is the class after it, or the end.)
fn filler_unless_before(phrase: &str) -> Option<&'static Regex> {
    match phrase {
        "in order to" => Some(&IN_ORDER_TO_UNLESS),
        "first-class" => Some(&FIRST_CLASS_UNLESS),
        "terminate" | "terminates" => Some(&TERMINATE_UNLESS),
        _ => None,
    }
}

/// `FILLER_ONLY_BEFORE`: fillers only before these words: "harness the queue" (a verb) is filler, "the test
/// harness starts" is not.
fn filler_only_before(phrase: &str) -> Option<&'static Regex> {
    match phrase {
        "harness" => Some(&HARNESS_ONLY_BEFORE),
        _ => None,
    }
}

/// Words of the tool (xpl's own names for the parts of an explainer), each with the reader's word. A tour that
/// explains code says "box" and "arrow", not "node" and "edge". Matched in lower case only (so `Node.js` and an
/// `LLM` pass), as whole words, outside code spans, in every title, summary, note and detail. A word the explainer
/// uses in the label or id of a box or a concept, or in a path a view shows, is the code's own word there (a
/// parser's syntax nodes, `anchors.ts`), so it passes; so does a word of the guide's title, of a view's question or
/// of a linked file's path. Outside tours only the senses that belong to xpl count (`XPL_SENSE`,
/// `CODE_TOOL_WORDS`), and quoted text is the code's.
pub const TOOL_WORDS: &[(&str, &str)] = &[
    ("node", "write \"box\" (on a map), or name the part"),
    ("nodes", "write \"boxes\" (on a map), or name the parts"),
    (
        "edge",
        "write \"arrow\", or say what it means (\"calls\", \"imports\")",
    ),
    (
        "edges",
        "write \"arrows\", or say what they mean (\"calls\", \"imports\")",
    ),
    ("anchor", "write \"code link\", or \"the linked code\""),
    ("anchors", "write \"code links\", or \"the linked code\""),
    ("anchored", "write \"linked to the code\""),
    (
        "evidence",
        "name the code that shows it (\"the test in `retry_test.go` shows ...\")",
    ),
    ("upsert", "write \"add or update\""),
    ("upserts", "write \"adds or updates\""),
    ("llm", "write \"Claude\", or drop it"),
    ("provenance", "say who wrote it (\"you\", \"Claude\")"),
    ("stub", "write \"a box for code outside this map\""),
    ("stubs", "write \"boxes for code outside this map\""),
    (
        "ghost",
        "write \"a box for code outside this map\", or \"a removed file\"",
    ),
    (
        "ghosts",
        "write \"boxes for code outside this map\", or \"removed files\"",
    ),
    ("overlay", "write \"an arrow the author added\""),
    ("overlays", "write \"arrows the author added\""),
    ("call-site", "write \"the code that calls it\""),
    ("call-sites", "write \"the code that calls it\""),
];

/// `TOOL_WORDS[word]`.
pub fn tool_word_hint(word: &str) -> Option<&'static str> {
    TOOL_WORDS
        .iter()
        .find(|(w, _)| *w == word)
        .map(|(_, hint)| *hint)
}

/// Absolute words: each is a claim about every case, which needs evidence (or a narrower word).
pub const ABSOLUTE_WORDS: &[&str] = &[
    "all",
    "every",
    "everything",
    "everywhere",
    "never",
    "always",
    "only",
    "everyone",
    "anything",
    "consistent",
    "consistently",
    "guaranteed",
    "guarantees",
];

string_enum! {
    /// `ABSOLUTE_IDIOMS[i].only`.
    pub enum IdiomPlace {
        End = "end",
        Connector = "connector",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AbsoluteIdiom {
    pub phrase: &'static str,
    pub only: Option<IdiomPlace>,
}

/// Idioms that contain an absolute word but claim nothing about every case ("does not match at all"). Matched as
/// whole phrases, case-insensitively; their words are not counted as absolutes. Some are idioms only in some
/// places: `end`, only before punctuation or the end of the text ("after all." but not "after all callers"), and
/// `connector`, also before a word such as "when" or "for" ("not at all for IPv6" but not "at all times").
pub const ABSOLUTE_IDIOMS: &[AbsoluteIdiom] = &[
    AbsoluteIdiom {
        phrase: "at all",
        only: Some(IdiomPlace::Connector),
    },
    AbsoluteIdiom {
        phrase: "after all",
        only: Some(IdiomPlace::End),
    },
    AbsoluteIdiom {
        phrase: "all along",
        only: Some(IdiomPlace::End),
    },
    AbsoluteIdiom {
        phrase: "above all",
        only: Some(IdiomPlace::End),
    },
    AbsoluteIdiom {
        phrase: "first of all",
        only: Some(IdiomPlace::End),
    },
    AbsoluteIdiom {
        phrase: "all in all",
        only: Some(IdiomPlace::End),
    },
    AbsoluteIdiom {
        phrase: "in all",
        only: Some(IdiomPlace::End),
    },
    AbsoluteIdiom {
        phrase: "all of a sudden",
        only: None,
    },
    AbsoluteIdiom {
        phrase: "once and for all",
        only: None,
    },
    AbsoluteIdiom {
        phrase: "all right",
        only: None,
    },
    AbsoluteIdiom {
        phrase: "for all I know",
        only: None,
    },
];

/// An absolute word after one of these is not a claim about every case ("not all", "if every").
const NOT_ABSOLUTE_AFTER: &[&str] = &["not", "if", "unless", "whether", "when", "almost", "nearly"];

/// "all", "every" or "only" before a count in digits quotes a measured result ("all 22 new cases pass", "only 4 of
/// the 22 fail"), which the test run proves. Words between them: "of", "the", "these", "those", "its", "their",
/// "one". A count in words ("all three") still counts as a claim.
const COUNTED: &[&str] = &["all", "every", "only"];
static COUNT_AFTER: LazyLock<Regex> =
    LazyLock::new(|| js_re(r"^\s+(?:(?i-u:of|the|these|those|its|their|one)\s+){0,3}[0-9]"));

/// Brand and product words in camelCase that are not code identifiers.
const CAMEL_WORDS: &[&str] = &[
    "iOS", "macOS", "iPadOS", "iPhone", "iPad", "eBay", "jQuery", "npm",
];

/// "only" claims that nothing else does it when it starts a sentence or clause ("Only the router calls it"), follows
/// one of these words ("the only caller") or comes before "by" or "from" ("called only by tests"). After a verb it
/// narrows what one thing does ("compares only the host part"), which is a precise claim, not one about every case.
const OWNER_BEFORE_ONLY: &[&str] = &["the", "its", "their", "your", "our"];

/// "only" before one of these words states a condition ("only when the port is valid"), not an absolute claim.
const CONDITION_AFTER_ONLY: &[&str] = &[
    "when", "if", "after", "before", "once", "while", "until", "with", "for", "in", "on",
];

/// A markdown mark: its name and where it is in a text.
#[derive(Clone, Copy)]
struct MarkdownMark {
    name: &'static str,
    /// The start and end of the first match in a text (code spans masked), as `pattern.exec(text)` finds it.
    find: fn(&str) -> Option<(usize, usize)>,
}

/// `/(?<![\w*])\*\*(?=\S)[^*\n]*?\S\*\*(?![\w*])/.exec(text)`, by hand (look-behind and look-ahead): the
/// start and end of the first match.
fn bold_stars(text: &str) -> Option<(usize, usize)> {
    let word_or_star = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '*';
    for (start, _) in text.match_indices("**") {
        if char_before(text, start).is_some_and(word_or_star) {
            continue;
        }
        let open = start + 2;
        if !char_at(text, open).is_some_and(|c| !crate::util::is_js_whitespace(c)) {
            continue;
        }
        // the lazy middle, shortest first; then one character that is no space, then `**`
        let mut middle = open;
        while let Some(last) = char_at(text, middle) {
            if !crate::util::is_js_whitespace(last) {
                let close = middle + last.len_utf8();
                if text[close..].starts_with("**")
                    && !char_at(text, close + 2).is_some_and(word_or_star)
                {
                    return Some((start, close + 2));
                }
            }
            if last == '*' || last == '\n' {
                break;
            }
            middle += last.len_utf8();
        }
    }
    None
}

/// `/(?<!\w)__(?=\S)[^_\n]*\s[^_\n]*?\S__(?!\w)/.exec(text)`, by hand: the first part longest first, then a
/// space, the lazy second part shortest first, a character that is no space and `__`, in the order the
/// backtracking engine tries them.
fn bold_underscores(text: &str) -> Option<(usize, usize)> {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let not_low_line_or_newline = |c: &char| *c != '_' && *c != '\n';
    for (start, _) in text.match_indices("__") {
        if char_before(text, start).is_some_and(word) {
            continue;
        }
        let open = start + 2;
        if !char_at(text, open).is_some_and(|c| !crate::util::is_js_whitespace(c)) {
            continue;
        }
        // the ends the first part may have, longest first
        let mut ends: Vec<usize> = vec![open];
        for (at, c) in text[open..].char_indices() {
            if !not_low_line_or_newline(&c) {
                break;
            }
            ends.push(open + at + c.len_utf8());
        }
        for &first_end in ends.iter().rev() {
            let Some(space) = char_at(text, first_end) else {
                continue;
            };
            if !crate::util::is_js_whitespace(space) {
                continue;
            }
            let mut second = first_end + space.len_utf8();
            while let Some(last) = char_at(text, second) {
                if !crate::util::is_js_whitespace(last) {
                    let close = second + last.len_utf8();
                    if text[close..].starts_with("__")
                        && !char_at(text, close + 2).is_some_and(word)
                    {
                        return Some((start, close + 2));
                    }
                }
                if !not_low_line_or_newline(&last) {
                    break;
                }
                second += last.len_utf8();
            }
        }
    }
    None
}

/// `/^ {0,3}#{1,6}[ \t]+\S/m`: a heading line (`^` after any of JavaScript's line terminators).
fn heading_mark(text: &str) -> Option<(usize, usize)> {
    static RE: LazyLock<Regex> = LazyLock::new(|| js_re(r"^ {0,3}#{1,6}[ \t]+\S"));
    let mut start = 0;
    loop {
        if let Some(m) = RE.find(&text[start..]) {
            return Some((start + m.start(), start + m.end()));
        }
        // the next line
        let rest = &text[start..];
        let (at, c) = rest.char_indices().find(|(_, c)| is_line_terminator(*c))?;
        start += at + c.len_utf8();
    }
}

/// The `[text](link)` pattern of the TypeScript, which backtracks in cubic time on `[a` repeated (finding C5);
/// the `regex` crate finds the same first match in linear time.
static LINK: LazyLock<Regex> = LazyLock::new(|| {
    js_re(
        r"\[[^\]\n]*[A-Za-z][^\]\n]*\]\((?:https?://|mailto:|\.{0,2}/|#|[A-Za-z0-9_.-]+\.[A-Za-z]{2,}(?:[/#?][^)\s]*)?\))[^)\s]*\)",
    )
});

fn link_mark(text: &str) -> Option<(usize, usize)> {
    LINK.find(text).map(|m| (m.start(), m.end()))
}

/// Inline markup: the viewer renders it in summaries, and a title or label would show it as-is. Each needs the shape
/// of real markup, so code does not match: `**kwargs` and `2**8` have no closing pair, `__init__` has no space
/// inside.
const EMPHASIS_MARKS: [MarkdownMark; 2] = [
    MarkdownMark {
        name: "**bold**",
        find: bold_stars,
    },
    MarkdownMark {
        name: "__bold__",
        find: bold_underscores,
    },
];

/// Markup a summary should not hold either: a heading line (a summary is one or two sentences, and inline rendering
/// shows the `#`) and a link (a summary sits next to the code; it points at code with backticks). `xs[0](y)` has no
/// URL or path, so it is not a link.
const BLOCK_MARKS: [MarkdownMark; 2] = [
    MarkdownMark {
        name: "# heading",
        find: heading_mark,
    },
    MarkdownMark {
        name: "[text](link)",
        find: link_mark,
    },
];

/// Markdown that a title or label would show as-is (titles and labels are plain text): `EMPHASIS_MARKS`, then
/// `BLOCK_MARKS`.
const MARKDOWN_MARKS: &[MarkdownMark] = &[
    EMPHASIS_MARKS[0],
    EMPHASIS_MARKS[1],
    BLOCK_MARKS[0],
    BLOCK_MARKS[1],
];

/// A mark found in a text: its name and the UTF-16 index of its text in the value.
struct FoundMark {
    name: &'static str,
    at: usize,
}

/// The marks of `marks` found in `value` (code spans left out), in text order.
fn find_marks(value: &str, marks: &[MarkdownMark]) -> Vec<FoundMark> {
    let text = without_code(&mask(value).text);
    let mut found: Vec<(&'static str, usize, usize)> = marks
        .iter()
        .filter_map(|mark| (mark.find)(&text).map(|(start, end)| (mark.name, start, end)))
        .collect();
    found.sort_by_key(|(_, start, _)| *start);
    found
        .into_iter()
        .map(|(name, start, end)| {
            let needle = js_trim(&text[start..end]);
            FoundMark {
                name,
                at: crate::util::utf16_index_of(value, needle, 0).unwrap_or(0),
            }
        })
        .collect()
}

/// `PLACEHOLDER`: a title that says nothing: `Fix 1`, `Note`, `Step 3`, `Part 2:`, `TODO`, or a bare number.
static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| {
    js_re(
        r"^(?:(?i-u:fix|note|step|part|section|change|item|point|slide|topic|tour|todo|tbd|untitled|title|heading|misc|details?|more|other)\s*#?[0-9]*|#?[0-9]+)\s*[.:]?$",
    )
});

/// `PLACEHOLDER_PREFIX`: `Fix 1:` / `Note:` at the start of a note without a heading: the viewer may make a title
/// of it.
static PLACEHOLDER_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    js_re(r"^\s*((?i-u:fix|note|step|part|section|change|item|point|todo|tbd)\s*#?[0-9]*)\s*:")
});

/// Code values that make no title on their own.
const CODE_LITERALS: &[&str] = &[
    "None",
    "null",
    "nil",
    "undefined",
    "true",
    "false",
    "True",
    "False",
    "NaN",
];

/// `HEADING`: `/^ {0,3}#{1,6}[ \t]+(.*?)(?:[ \t]+#+)?[ \t]*$/`.
static HEADING: LazyLock<Regex> =
    LazyLock::new(|| js_re(r"^ {0,3}#{1,6}[ \t]+({dot}*?)(?:[ \t]+#+)?[ \t]*$"));

/// `TODO` as a word (not `TODOs` in a name such as `TODO_LIST`, not inside code spans: those are masked first):
/// the start of each, as `/(?<![\p{L}\p{N}_])TODO(?![\p{L}\p{N}_])/gu` finds them.
fn todo_words(text: &str) -> Vec<usize> {
    text.match_indices("TODO")
        .filter(|(at, _)| {
            !char_before(text, *at).is_some_and(letter_digit_or_underscore)
                && !char_at(text, at + 4).is_some_and(letter_digit_or_underscore)
        })
        .map(|(at, _)| at)
        .collect()
}

/// Where a text holds a draft's placeholder (`todo-left`): the index of its first `TODO`.
fn todo_at(masked: &Masked) -> Option<usize> {
    if !masked.text.contains("TODO") {
        return None;
    }
    todo_words(&masked.text).first().copied()
}

/// What a compact place (a box, an arrow, a chip, a list row, a breadcrumb, a menu, the page title) shows of
/// `text`. A written text shows as it is. A draft's placeholder is an instruction to the author, kept whole
/// where the author writes (the details panel, the edit forms, the draft banner, `xpl lint`); here it shows
/// what is known, marked: the name it holds, `TODO: 1-3 plain words for this part (now: worker)` as
/// `worker (TODO)`; words written before it, `Where to go next: TODO: …` as `Where to go next: TODO`; else
/// `TODO` alone.
pub fn short_text(text: &str) -> String {
    let Some(known) = draft_known(text) else {
        return text.to_string();
    };
    if !known.before.is_empty() {
        return format!("{} TODO", known.before);
    }
    if known.name.is_empty() {
        "TODO".to_string()
    } else {
        format!("{} (TODO)", known.name)
    }
}

/// `short_text` for a page where nobody is writing (`xpl live`): what is known of a draft's placeholder, without
/// the mark (`worker`, `Where to go next:`), and `""` when nothing is known, for the caller to show nothing or
/// its own words. A written text shows as it is.
pub fn quiet_text(text: &str) -> String {
    let Some(known) = draft_known(text) else {
        return text.to_string();
    };
    if known.before.is_empty() {
        known.name
    } else {
        known.before
    }
}

struct DraftKnown {
    before: String,
    name: String,
}

/// The words before a draft's `TODO`, and the `(now: …)` name after it; `None` for a written text.
fn draft_known(text: &str) -> Option<DraftKnown> {
    static NOW: LazyLock<Regex> = LazyLock::new(|| js_re(r"\(now: ([^)]+)\)"));
    if !text.contains("TODO") {
        return None;
    }
    let masked = mask(text);
    let at = todo_at(&masked)?;
    let before = js_trim(&unmask(&masked.text[..at], &masked.spans)).to_string();
    let now = NOW.captures(&masked.text[at..]);
    // (a code span in it shows as plain text, as everywhere a label is drawn)
    let name = match now.and_then(|now| now.get(1)) {
        Some(group) => js_trim(&strip_backtick_pairs(&unmask(
            group.as_str(),
            &masked.spans,
        )))
        .to_string(),
        None => String::new(),
    };
    Some(DraftKnown { before, name })
}

/// `text.replace(/(`+)(.*?)\1/g, "$2")`: each run of backticks, the shortest text after it on the same line, and
/// as many backticks again become that text. Where the whole run finds no closing run, a shorter opening run is
/// tried, as the backtracking engine does.
fn strip_backtick_pairs(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut p = 0;
    while p < bytes.len() {
        if bytes[p] != b'`' {
            p += 1;
            continue;
        }
        let run = bytes[p..].iter().take_while(|&&b| b == b'`').count();
        let mut found = None;
        for k in (1..=run).rev() {
            let content = p + k;
            let mut e = content;
            while e <= bytes.len() {
                if bytes.len() - e >= k && bytes[e..e + k].iter().all(|&b| b == b'`') {
                    found = Some((content, e, e + k));
                    break;
                }
                if e == bytes.len() {
                    break;
                }
                let c = char_at(text, e).unwrap_or(' ');
                if is_line_terminator(c) {
                    break;
                }
                e += c.len_utf8();
            }
            if found.is_some() {
                break;
            }
        }
        match found {
            Some((content, close, end)) => {
                out.push_str(&text[last..p]);
                out.push_str(&text[content..close]);
                last = end;
                p = end;
            }
            None => p += 1,
        }
    }
    out.push_str(&text[last..]);
    out
}

/// Abbreviations whose period does not end a sentence.
const ABBREVIATIONS: &[&str] = &[
    "e.g", "i.e", "etc", "vs", "cf", "approx", "incl", "esp", "resp",
];

// ─── Text helpers ───────────────────────────────────────────────────────────────────────────────

const OPEN: char = '\u{E000}';
const CLOSE: char = '\u{E001}';

/// Text with its code spans replaced by placeholders, and the spans to restore them.
#[derive(Clone, Debug)]
struct Masked {
    text: String,
    spans: Vec<String>,
}

/// Drops fenced code blocks and replaces inline code spans by placeholders that count as one word.
fn mask(markdown: &str) -> Masked {
    let no_fences = without_fences(markdown);
    let mut spans: Vec<String> = Vec::new();
    let text = replace_code_spans(&no_fences, |span| {
        spans.push(span.to_string());
        format!("{OPEN}{}{CLOSE}", spans.len() - 1)
    });
    Masked { text, spans }
}

/// Is `at` the start of a line, as `^` with the `m` flag sees it (after any of the four line terminators)?
fn line_start(text: &str, at: usize) -> bool {
    at == 0 || char_before(text, at).is_some_and(is_line_terminator)
}

/// `^ {0,3}(```|~~~)` at `at`: the fence and the offset after it.
fn fence_open(text: &str, at: usize) -> Option<(&'static str, usize)> {
    let spaces = text.as_bytes()[at..]
        .iter()
        .take_while(|&&b| b == b' ')
        .count();
    if spaces > 3 {
        return None;
    }
    let rest = &text[at + spaces..];
    if rest.starts_with("```") {
        Some(("```", at + spaces + 3))
    } else if rest.starts_with("~~~") {
        Some(("~~~", at + spaces + 3))
    } else {
        None
    }
}

/// `markdown.replace(/^ {0,3}(```|~~~)[^\n]*\n[\s\S]*?(?:^ {0,3}\1[^\n]*$|(?![\s\S]))/gm, "")`, by hand (the
/// pattern has a back-reference): a fence line, then everything up to and with the first line that starts with
/// the same fence (up to its `\n`), or to the end of the text.
fn without_fences(text: &str) -> String {
    if !text.contains("```") && !text.contains("~~~") {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut pos = 0;
    while pos < text.len() {
        if line_start(text, pos) {
            if let Some(end) = fence_block(text, pos) {
                out.push_str(&text[last..pos]);
                last = end;
                pos = end;
                continue;
            }
        }
        pos = next_char(text, pos);
    }
    out.push_str(&text[last..]);
    out
}

/// The end of the fenced block that starts at line start `at`, if one does.
fn fence_block(text: &str, at: usize) -> Option<usize> {
    let (fence, after) = fence_open(text, at)?;
    let mut line = after + text[after..].find('\n')? + 1;
    loop {
        if let Some((closer, end)) = fence_open(text, line) {
            if closer == fence {
                return Some(end + text[end..].find('\n').unwrap_or(text.len() - end));
            }
        }
        if line == text.len() {
            return Some(line);
        }
        // the next line start: after the next line terminator, else the end of the text
        line = match text[line..]
            .char_indices()
            .find(|(_, c)| is_line_terminator(*c))
        {
            Some((offset, c)) => line + offset + c.len_utf8(),
            None => text.len(),
        };
    }
}

/// `text.replace(/(`+)([\s\S]*?[^`])\1(?!`)/g, f)`, by hand: the TypeScript pattern backtracks in cubic time on a
/// long run of unclosed backticks (finding C5). A span opens with a run of backticks (or, where no closing run
/// fits, a shorter part of it) and closes at the first later run of exactly as many backticks, with at least one
/// character between that is not a backtick right before the closing run.
fn replace_code_spans(text: &str, mut f: impl FnMut(&str) -> String) -> String {
    if !text.contains('`') {
        return text.to_string();
    }
    let bytes = text.as_bytes();
    // the maximal runs of backticks, their starts by length
    let mut runs: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            runs.entry(i - start).or_default().push(start);
        } else {
            i += 1;
        }
    }
    let close_after = |k: usize, content: usize| -> Option<usize> {
        let starts = runs.get(&k)?;
        let first = starts.partition_point(|&start| start < content + 1);
        starts.get(first).map(|start| start + k)
    };
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut p = 0;
    while p < bytes.len() {
        if bytes[p] != b'`' {
            p += 1;
            continue;
        }
        let run = bytes[p..].iter().take_while(|&&b| b == b'`').count();
        let end = (1..=run).rev().find_map(|k| close_after(k, p + k));
        match end {
            Some(end) => {
                out.push_str(&text[last..p]);
                out.push_str(&f(&text[p..end]));
                last = end;
                p = end;
            }
            None => p += 1,
        }
    }
    out.push_str(&text[last..]);
    out
}

static PLACEHOLDER_RE: LazyLock<Regex> = LazyLock::new(|| js_re(r"\x{E000}([0-9]+)\x{E001}"));

/// The masked text with its code spans back in.
fn unmask(text: &str, spans: &[String]) -> String {
    if !text.contains(OPEN) {
        return text.to_string();
    }
    PLACEHOLDER_RE
        .replace_all(text, |caps: &regex::Captures<'_>| {
            caps[1]
                .parse::<usize>()
                .ok()
                .and_then(|i| spans.get(i))
                .cloned()
                .unwrap_or_default()
        })
        .into_owned()
}

/// The masked text without its code spans (for word checks).
fn without_code(text: &str) -> String {
    if !text.contains(OPEN) {
        return text.to_string();
    }
    PLACEHOLDER_RE.replace_all(text, " ").into_owned()
}

/// Plain text of markdown: links become their text, emphasis marks and backticks go.
fn plain_text(text: &str) -> String {
    static LINK_TEXT: LazyLock<Regex> = LazyLock::new(|| js_re(r"!?\[([^\]]*)\]\([^)]*\)"));
    let text = LINK_TEXT.replace_all(text, "$1");
    let text: String = text.chars().filter(|&c| c != '*' && c != '`').collect();
    js_trim(&collapse_ws(&text)).to_string()
}

/// A row of a markdown table (a line that starts and ends with `|`; code spans are masked, so their `|` is not).
static TABLE_ROW: LazyLock<Regex> = LazyLock::new(|| js_re(r"^\|{dot}*\|$"));
/// The rule under a table's header row: `| --- | :-: |`.
static TABLE_RULE: LazyLock<Regex> = LazyLock::new(|| js_re(r"^\|[\s:|-]+\|$"));

/// The end of each sentence of a block: `/[.!?]+["')\]*_]*(?=\s|$)/g`, as offsets of the match.
fn sentence_ends(block: &str) -> Vec<(usize, usize)> {
    let bytes = block.as_bytes();
    let mut out = Vec::new();
    let mut p = 0;
    while p < bytes.len() {
        if !matches!(bytes[p], b'.' | b'!' | b'?') {
            p += 1;
            continue;
        }
        let mut end = p;
        while end < bytes.len() && matches!(bytes[end], b'.' | b'!' | b'?') {
            end += 1;
        }
        while end < bytes.len() && matches!(bytes[end], b'"' | b'\'' | b')' | b']' | b'*' | b'_') {
            end += 1;
        }
        // a shorter match ends before a character of the two classes, which is no white space: only the
        // longest can be followed by white space or the end
        if char_at(block, end).is_none_or(crate::util::is_js_whitespace) {
            out.push((p, end));
            p = end;
        } else {
            p += 1;
        }
    }
    out
}

/// The sentences of a masked text: paragraphs and list items are split apart, then each at `.`, `!` or `?`
/// followed by white space (not after `e.g.`, `i.e.`, `etc.`, ...). Heading lines are left out (titles are checked
/// on their own). Each cell of a table row is read on its own, so a row is never one long sentence; the rule
/// under the header row is left out.
fn sentences(masked: &str) -> Vec<String> {
    let mut out = Vec::new();
    for block in paragraphs(masked) {
        let mut start = 0;
        for (index, end) in sentence_ends(&block) {
            // the word before the mark: `/([A-Za-z.]+)\.*$/` after the marks at the end are cut
            let head = block[start..index + 1].trim_end_matches(['.', '!', '?']);
            let run = head
                .bytes()
                .rev()
                .take_while(|b| b.is_ascii_alphabetic() || *b == b'.')
                .count();
            let word = head[head.len() - run..].to_ascii_lowercase();
            if block.as_bytes()[index] == b'.'
                && ABBREVIATIONS.contains(&word.strip_suffix('.').unwrap_or(&word))
            {
                continue;
            }
            let sentence = js_trim(&block[start..end]);
            if !sentence.is_empty() {
                out.push(sentence.to_string());
            }
            start = end;
        }
        let rest = js_trim(&block[start..]);
        if !rest.is_empty() {
            out.push(rest.to_string());
        }
    }
    out
}

/// The paragraphs of a masked text, each on one line: blocks between blank lines, each list item and each table
/// cell on its own; headings and the rule under a table's header row left out.
fn paragraphs(masked: &str) -> Vec<String> {
    static ITEM: LazyLock<Regex> = LazyLock::new(|| js_re(r"^(?:[-*+]|[0-9]+[.)])\s+({dot}*)$"));
    static CHECKBOX: LazyLock<Regex> = LazyLock::new(|| js_re(r"^\[[ xX]\]\s+"));
    static QUOTE_MARK: LazyLock<Regex> = LazyLock::new(|| js_re(r"^>\s?"));
    let mut blocks: Vec<String> = Vec::new();
    let mut current: Vec<String> = Vec::new();
    let flush = |current: &mut Vec<String>, blocks: &mut Vec<String>| {
        if !current.is_empty() {
            blocks.push(current.join(" "));
        }
        current.clear();
    };
    for raw in masked.split('\n') {
        let line = js_trim(raw);
        if line.is_empty() || HEADING.is_match(raw) {
            flush(&mut current, &mut blocks);
            continue;
        }
        if TABLE_ROW.is_match(line) {
            flush(&mut current, &mut blocks);
            if !TABLE_RULE.is_match(line) {
                for cell in line[1..line.len() - 1].split('|') {
                    let cell = js_trim(cell);
                    if !cell.is_empty() {
                        blocks.push(cell.to_string());
                    }
                }
            }
            continue;
        }
        if let Some(item) = ITEM.captures(line) {
            flush(&mut current, &mut blocks);
            let text = item.get(1).map_or("", |m| m.as_str());
            current.push(CHECKBOX.replace(text, "").into_owned());
        } else {
            current.push(QUOTE_MARK.replace(line, "").into_owned());
        }
    }
    flush(&mut current, &mut blocks);
    blocks
}

/// Words of a masked sentence: tokens with a letter or digit; a code span counts as one word.
fn words(masked: &str) -> Vec<&str> {
    split_ws(masked)
        .into_iter()
        .filter(|token| {
            token
                .chars()
                .any(|c| c == OPEN || is_letter(c) || is_number(c))
        })
        .collect()
}

/// `text` cut to about `max` characters around `at` (a UTF-16 index), with ellipses where cut.
fn excerpt_at(text: &str, at: usize, max: usize) -> String {
    let flat = collapse_ws(text);
    let flat = js_trim(&flat);
    let len = utf16_len(flat);
    if len <= max {
        return flat.to_string();
    }
    let at = at as i64;
    let mut start = 0i64.max((at - (max / 3) as i64).min(len as i64 - max as i64));
    // start at a word boundary
    if start > 0 {
        if let Some(space) = crate::util::utf16_index_of(flat, " ", start as usize) {
            if (space as i64) < at {
                start = space as i64 + 1;
            }
        }
    }
    let start = start as usize;
    let end = len.min(start + max);
    format!(
        "{}{}{}",
        if start > 0 { "…" } else { "" },
        js_trim(utf16_slice(flat, start, end)),
        if end < len { "…" } else { "" }
    )
}

fn excerpt(text: &str) -> String {
    excerpt_at(text, 0, LINT_LIMITS.quote_chars)
}

/// The body of `wordPattern(phrase)`: its words with `\s+` between them, case-insensitive (`/iu`) or not (`/u`,
/// the tool words). The look-behind and look-ahead around it (`[\p{L}\p{N}_'-]`, so `-` and `'` belong to words)
/// are checked by `word_matches`.
fn word_pattern(phrase: &str, ignore_case: bool) -> Regex {
    let body: Vec<String> = split_ws(phrase)
        .iter()
        .map(|word| regex::escape(word))
        .collect();
    js_re(&format!(
        "{}{}",
        if ignore_case { "(?i)" } else { "" },
        body.join(r"\s+")
    ))
}

/// Every whole-word match of a word pattern in `text`.
fn word_matches(body: &Regex, text: &str) -> Vec<(usize, usize)> {
    matches_between(body, text, not_wordish_before, not_wordish_next)
}

/// Fillers only at the start of a clause: "Note that ..." is filler, "a note that lists them" is not.
const CLAUSE_START_FILLERS: &[&str] = &["note that", "keep in mind"];

struct PhrasePattern {
    phrase: &'static str,
    body: Regex,
}

static FILLER_PATTERNS: LazyLock<Vec<PhrasePattern>> = LazyLock::new(|| {
    let mut phrases: Vec<&'static str> = FILLER_WORDS.iter().map(|(phrase, _)| *phrase).collect();
    // longer phrases first, so "delve into" wins over "delve"
    phrases.sort_by_key(|phrase| std::cmp::Reverse(utf16_len(phrase)));
    phrases
        .into_iter()
        .map(|phrase| PhrasePattern {
            phrase,
            body: word_pattern(phrase, true),
        })
        .collect()
});
static ABSOLUTE_PATTERNS: LazyLock<Vec<PhrasePattern>> = LazyLock::new(|| {
    ABSOLUTE_WORDS
        .iter()
        .map(|&phrase| PhrasePattern {
            phrase,
            body: word_pattern(phrase, true),
        })
        .collect()
});

/// `BEFORE_END`: `(?=\s*(?:[,.;:!?)]|$))`.
fn before_end(rest: &str) -> bool {
    let rest = rest.trim_start_matches(crate::util::is_js_whitespace);
    rest.is_empty() || rest.starts_with([',', '.', ';', ':', '!', '?', ')'])
}

/// `BEFORE_CONNECTOR`: `BEFORE_END`, or a word that opens a clause (case-insensitive, `/iu`).
fn before_connector(rest: &str) -> bool {
    static CONNECTOR: LazyLock<Regex> = LazyLock::new(|| {
        js_re(
            r"^(?i:when|if|unless|for|in|on|and|but|or|because|until|since|with|to|by|so|then|yet|here|there|now)(?:$|[^\p{L}\p{N}_'-])",
        )
    });
    if before_end(rest) {
        return true;
    }
    CONNECTOR.is_match(rest.trim_start_matches(crate::util::is_js_whitespace))
}

static IDIOM_PATTERNS: LazyLock<Vec<(Regex, Option<IdiomPlace>)>> = LazyLock::new(|| {
    ABSOLUTE_IDIOMS
        .iter()
        .map(|idiom| (word_pattern(idiom.phrase, true), idiom.only))
        .collect()
});

/// What comes right before `index` in a masked text: the start of a clause, a word, or a code span.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Before {
    Start,
    Code,
    Word(String),
}

/// The run of `[\p{L}\p{N}_'’.]` that ends `text`.
fn trailing_name(text: &str) -> &str {
    let start = text
        .char_indices()
        .rev()
        .take_while(|(_, c)| matches!(c, '_' | '\'' | '’' | '.') || is_letter(*c) || is_number(*c))
        .last()
        .map_or(text.len(), |(at, _)| at);
    &text[start..]
}

fn token_before(text: &str, index: usize) -> Before {
    let head = js_trim_end(&text[..index]);
    if head.is_empty()
        || head.ends_with([
            '.', ';', ':', '!', '?', ',', '(', '[', '{', '"', '“', '—', '–', '-',
        ])
    {
        return Before::Start;
    }
    if head.ends_with(CLOSE) || head.ends_with('`') {
        return Before::Code;
    }
    let word = trailing_name(head);
    if word.is_empty() {
        Before::Start
    } else {
        Before::Word(word.to_lowercase())
    }
}

/// The word right after `index` (lowercase), or `None` (code, punctuation, the end).
fn word_after(text: &str, index: usize) -> Option<String> {
    let rest = &text[index..];
    let after_space = rest.trim_start_matches(crate::util::is_js_whitespace);
    if after_space.len() == rest.len() {
        return None;
    }
    let word: String = after_space
        .chars()
        .take_while(|&c| c == '\'' || c == '’' || is_letter(c) || is_number(c))
        .collect();
    if word.is_empty() {
        None
    } else {
        Some(word.to_lowercase())
    }
}

/// Words that open a clause: "only" after one of them claims that nothing else does it ("now only `URL` ..."). Not
/// "that" or "which": "a helper that only reads the header" narrows what one thing does.
const CLAUSE_WORDS: &[&str] = &[
    "and", "but", "or", "so", "now", "then", "here", "there", "where", "because", "while", "since",
    "today", "yet",
];

/// Is this "only" a claim about every case? Yes at the start of a clause ("Only the router calls it", "now only
/// `URL` checks it"), after "the"/"its"/... ("the only caller") and before "by"/"from" ("called only by tests"). No
/// after a verb or a noun ("compares only the host part", "the host part only") or after "otherwise" (the other
/// branch of a condition): there it narrows the claim, which is what the rule asks for.
fn claims_only(text: &str, from: usize, to: usize) -> bool {
    let next = word_after(text, to);
    if next.as_deref() == Some("by") || next.as_deref() == Some("from") {
        return true;
    }
    match token_before(text, from) {
        Before::Start => true,
        Before::Code => false,
        Before::Word(word) => {
            OWNER_BEFORE_ONLY.contains(&word.as_str()) || CLAUSE_WORDS.contains(&word.as_str())
        }
    }
}

/// Words before "all" that make it part of the claim ("of all", "now all", "calls all"), not a closing "all".
const NOT_LIST_END: &[&str] = &[
    "of", "for", "to", "in", "on", "at", "by", "with", "from", "into", "about", "after", "before",
    "above", "below", "over", "under", "through", "across", "between", "is", "are", "was", "were",
    "be", "been", "being", "not", "now", "then", "and", "or", "but", "so", "that", "which", "who",
    "if", "when", "once", "while", "than", "as", "has", "have", "had", "do", "does", "did", "can",
    "will", "would", "should", "must", "may", "might", "almost", "nearly", "also", "still",
    "since",
];
/// Words after "all" that make it a quantifier of what follows ("all the routes", "all three", "all of them").
const QUANTIFIED_AFTER_ALL: &[&str] = &[
    "the", "of", "these", "those", "its", "their", "his", "her", "our", "your", "my", "two",
    "three", "four", "five", "six", "seven", "eight", "nine", "ten", "other",
];

/// Does this "all" close a list that names the cases ("URL, `TrustedHostMiddleware` and `Host.matches` all call
/// `parse_host_header`")? Then the sentence names every site, which is what the rule asks for. Needs an "and"
/// earlier in the clause, code or a name right before "all" (a code span, a dotted name, an identifier with `_`, or
/// a word with a capital inside or a capital that does not start the sentence), and a verb-like word after it (not
/// "the", a number or a plural noun). "each route and each endpoint all have ..." still counts: categories are not
/// named cases.
fn closes_named_list(text: &str, from: usize, to: usize) -> bool {
    static NAME_INSIDE: LazyLock<Regex> = LazyLock::new(|| js_re(r"[._]|\p{Ll}\p{Lu}"));
    static CAPITAL_FIRST: LazyLock<Regex> = LazyLock::new(|| js_re(r"^\p{Lu}"));
    match token_before(text, from) {
        Before::Start => return false,
        Before::Word(word) => {
            if NOT_LIST_END.contains(&word.as_str()) {
                return false;
            }
            let raw = trailing_name(js_trim_end(&text[..from]));
            if !NAME_INSIDE.is_match(raw) && !CAPITAL_FIRST.is_match(raw) {
                return false;
            }
        }
        Before::Code => {}
    }
    let Some(next) = word_after(text, to) else {
        return false;
    };
    if QUANTIFIED_AFTER_ALL.contains(&next.as_str())
        || next.starts_with(|c: char| c.is_ascii_digit())
    {
        return false;
    }
    // "all routes": `/[a-z]{3,}s$/` and not `/(?:ss|us|is)$/`
    if let Some(stem) = next.strip_suffix('s') {
        let letters = stem
            .bytes()
            .rev()
            .take_while(u8::is_ascii_lowercase)
            .count();
        if letters >= 3 && !(next.ends_with("ss") || next.ends_with("us") || next.ends_with("is")) {
            return false;
        }
    }
    // the clause so far: a dot inside a name (`Host.matches`) does not end it
    let head = &text[..from];
    let clause_start = head
        .char_indices()
        .rev()
        .find(|&(at, c)| {
            matches!(c, '.' | ';' | ':' | '!' | '?')
                && char_at(head, at + 1).is_none_or(crate::util::is_js_whitespace)
        })
        .map_or(0, |(at, _)| at + 1);
    let clause = &head[clause_start..];
    clause.match_indices("and").any(|(at, _)| {
        if char_before(clause, at).is_some_and(letter_digit_or_underscore) {
            return false;
        }
        let rest = &clause[at + 3..];
        let after_space = rest.trim_start_matches(crate::util::is_js_whitespace);
        after_space.len() < rest.len() && !after_space.is_empty()
    })
}

/// "outside everything", "around everything": a position (the outermost layer), not a claim about every case.
const POSITION_BEFORE_EVERYTHING: &[&str] = &["outside", "around"];

/// `text` with the absolute idioms blanked out (same length, so indexes still point into `text`).
fn without_idioms(text: &str) -> String {
    let mut out = text.to_string();
    for (body, only) in IDIOM_PATTERNS.iter() {
        let found = matches_between(body, &out, not_wordish_before, |rest| {
            not_wordish_next(rest)
                && match only {
                    Some(IdiomPlace::End) => before_end(rest),
                    Some(IdiomPlace::Connector) => before_connector(rest),
                    None => true,
                }
        });
        out = blank(&out, &found);
    }
    out
}

/// `text` with the parts at `ranges` (in order, not overlapping) replaced by spaces, byte for byte.
fn blank(text: &str, ranges: &[(usize, usize)]) -> String {
    if ranges.is_empty() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for &(start, end) in ranges {
        out.push_str(&text[last..start]);
        out.extend(std::iter::repeat_n(' ', end - start));
        last = end;
    }
    out.push_str(&text[last..]);
    out
}

/// Words after "It"/"This" that make the sentence start with a verb (with "It"/"This" as a vague subject).
const VERBS: &[&str] = &[
    "is", "was", "has", "had", "does", "did", "can", "could", "will", "would", "should", "must",
    "may", "might", "isn't", "doesn't", "can't", "won't",
];
/// Adverbs that may stand between "It" and its verb ("It also calls ...").
const ADVERBS: &[&str] = &[
    "also", "then", "now", "only", "still", "first", "always", "never", "just", "simply",
    "usually", "often", "already", "again", "finally", "really",
];

/// `/^[a-z]{3,}$/`.
fn lower_ascii_word(word: &str, min: usize) -> bool {
    word.len() >= min && word.bytes().all(|b| b.is_ascii_lowercase())
}

/// A lowercase word in -s that may be a verb ("calls", "says"); not one in -ss, -us, -is, -os or -as (class, status).
fn in_s(word: &str) -> bool {
    lower_ascii_word(word, 3)
        && word.ends_with('s')
        && !["ss", "us", "is", "os", "as"]
            .iter()
            .any(|end| word.ends_with(end))
}

/// Is `word` (as written, after "It" or "This") a verb? Auxiliaries, lowercase -s forms (calls, stores, means; not
/// class, status, bus) and, after "It" only, -ed forms ("It returned"; "This cached value" is an adjective).
fn looks_like_verb(word: &str, subject: &str) -> bool {
    // `word` is ASCII (`[A-Za-z']+`)
    let lower = word.to_ascii_lowercase();
    if VERBS.contains(&lower.as_str()) {
        return true;
    }
    if word != lower {
        return false; // "This Request ...": a name
    }
    if NOUNS_IN_S.contains(&word) {
        return false; // "This series of calls ..."
    }
    if in_s(word) {
        return true;
    }
    subject == "It" && word.len() >= 5 && word.ends_with("ed") && lower_ascii_word(word, 5)
}

/// Nouns that end in -s like a verb: "This series", "This lens".
const NOUNS_IN_S: &[&str] = &["series", "species", "news", "lens", "means"];

/// Plural auxiliaries and modals: "These are", "Those can".
const PLURAL_VERBS: &[&str] = &[
    "are", "were", "have", "had", "do", "did", "can", "could", "will", "would", "should", "must",
    "may", "might", "aren't", "weren't", "don't", "can't", "won't",
];

/// `text.replace(/^[\s"'(*_]+/, "")`.
fn without_opening_marks(text: &str) -> &str {
    text.trim_start_matches(|c: char| {
        crate::util::is_js_whitespace(c) || matches!(c, '"' | '\'' | '(' | '*' | '_')
    })
}

/// The bare subject a sentence starts with, or `None`: "It" or "This" and a verb ("It calls", "This is",
/// "It's"), "They" and a word ("They check"), "These" or "Those" and an auxiliary ("These are"), or an empty
/// "There is" / "There are" (returned as that phrase). "These files hold ..." names its subject.
fn bare_subject(masked: &str) -> Option<String> {
    // `(?![\w'])` after the verb is the class after it, or the end
    static THERE: LazyLock<Regex> = LazyLock::new(|| {
        js_re(r"^There(?:['’]s|\s+(is|are|was|were|isn't|aren't))(?:$|[^A-Za-z0-9_'])")
    });
    static THEY: LazyLock<Regex> = LazyLock::new(|| js_re(r"^They(?:['’](?:re|ve|ll|d))?\s+[a-z]"));
    static THESE: LazyLock<Regex> = LazyLock::new(|| js_re(r"^(These|Those)\s+([A-Za-z']+)"));
    static ITS: LazyLock<Regex> = LazyLock::new(|| js_re(r"^(?:It|This)['’]s\s"));
    static IT: LazyLock<Regex> =
        LazyLock::new(|| js_re(r"^(It|This)\s+([A-Za-z']+)(?:\s+([A-Za-z']+))?"));
    let code_free = without_code(masked);
    let text = without_opening_marks(&code_free);
    if let Some(there) = THERE.captures(text) {
        return Some(format!(
            "There {}",
            there.get(1).map_or("is", |m| m.as_str())
        ));
    }
    if THEY.is_match(text) {
        return Some("They".to_string());
    }
    if let Some(these) = THESE.captures(text) {
        if PLURAL_VERBS.contains(&these[2].to_ascii_lowercase().as_str()) {
            return Some(these[1].to_string());
        }
    }
    if ITS.is_match(text) {
        return Some(if text.starts_with("It") { "It" } else { "This" }.to_string());
    }
    let m = IT.captures(text)?;
    let subject = &m[1];
    let second = &m[2];
    if looks_like_verb(second, subject) {
        return Some(subject.to_string());
    }
    if let Some(third) = m.get(3) {
        if ADVERBS.contains(&second.to_ascii_lowercase().as_str())
            && looks_like_verb(third.as_str(), subject)
        {
            return Some(subject.to_string());
        }
    }
    None
}

/// Forms of "be" (and "get": "gets written") that make a passive with a past participle ("is written", "were not
/// shown"). "being" may follow one ("is being retried").
const BE: &str = "am|is|are|was|were|be|been|being|isn't|aren't|wasn't|weren't|get|gets|got|gotten";
/// Up to two adverbs may stand between "be" and its participle ("is not shown", "is not yet written", "is quickly
/// loaded"): these, or any word in -ly.
const PASSIVE_ADVERBS: &str = "not|never|also|only|then|still|always|first|already|usually|often|now|later|again|automatically|both|each|all|yet|even|just";
/// `PASSIVE`, `/giu`: the look-behind before "be" is checked by hand, and the look-ahead after the participle is
/// the class after it, or the end (the participle is group 1, and the match of JavaScript ends with it).
static PASSIVE: LazyLock<Regex> = LazyLock::new(|| {
    js_re(&format!(
        r"(?i)(?:{BE})\s+(?:being\s+)?(?:(?:{PASSIVE_ADVERBS}|[a-z]+ly)\s+){{0,2}}(?:(?:re|pre|co)-)?([a-z]+)(?:$|[^\p{{L}}\p{{N}}_'-])"
    ))
});
/// Irregular past participles; regular ones end in -ed.
const IRREGULAR_PARTICIPLES: &[&str] = &[
    "built",
    "made",
    "kept",
    "shown",
    "drawn",
    "written",
    "given",
    "taken",
    "found",
    "held",
    "run",
    "seen",
    "sent",
    "read",
    "left",
    "put",
    "known",
    "thrown",
    "chosen",
    "broken",
    "hidden",
    "bound",
    "brought",
    "caught",
    "fed",
    "told",
    "thought",
    "understood",
    "meant",
    "paid",
    "said",
    "sold",
    "shut",
    "split",
    "spent",
    "stuck",
    "taught",
    "lost",
    "led",
    "laid",
    "hit",
    "cut",
    "dealt",
    "grown",
    "begun",
    "overridden",
    "overwritten",
    "rewritten",
    "redrawn",
    "rebuilt",
    "rerun",
    "withheld",
    "forgotten",
    "forbidden",
    "driven",
    "ridden",
    "spoken",
    "stolen",
    "frozen",
    "woken",
    "torn",
    "worn",
    "sworn",
    "shaken",
    "mistaken",
    "undertaken",
    "arisen",
    "fallen",
    "sought",
    "lent",
    "lit",
    "shed",
    "set",
    "reset",
    "preset",
    "done",
    "undone",
    "redone",
    "cast",
    "spread",
    "spun",
    "upheld",
    "struck",
    "wound",
    "hung",
    "shut",
    "sped",
    "won",
];
/// Words in -ed that are adjectives after "be" ("based on", "tired"), or not participles at all ("need").
const NOT_PARTICIPLES: &[&str] = &[
    "based",
    "supposed",
    "interested",
    "tired",
    "concerned",
    "pleased",
    "detailed",
    "advanced",
    "experienced",
    "complicated",
    "sophisticated",
    "dedicated",
    "varied",
    "need",
    "speed",
    "seed",
    "feed",
    "bleed",
    "breed",
    "embed",
    "hundred",
    "kindred",
    "naked",
    "wicked",
    "sacred",
    "rugged",
    "shred",
    "unchanged",
    "indeed",
    "undefined",
    "unused",
    "unrelated",
    "unsupported",
    "unexpected",
    "untested",
    "unnamed",
    "unsigned",
    "unchecked",
    "unhandled",
    "unresolved",
    "unaffected",
    "unmodified",
    "uncommitted",
    "untracked",
    "unsaved",
    "outdated",
    "nested",
    "deprecated",
    "malformed",
];

/// The passive clauses of a sentence (code spans left out): `be` + a past participle, as written.
fn passives(masked: &str) -> Vec<String> {
    // `/\b(?:from|without|of|for|after|before)\s+$/i`
    static GERUND_AFTER: LazyLock<Regex> =
        LazyLock::new(|| js_re(r"\b(?i-u:from|without|of|for|after|before)\s+$"));
    let text = without_code(masked);
    let mut out = Vec::new();
    let mut pos = 0;
    while pos <= text.len() {
        let Some(m) = PASSIVE.captures_at(&text, pos) else {
            break;
        };
        let (start, participle) = match (m.get(0), m.get(1)) {
            (Some(whole), Some(participle)) => (whole.start(), participle),
            _ => break,
        };
        if char_before(&text, start).is_some_and(wordish) {
            pos = next_char(&text, start);
            continue;
        }
        // JavaScript's match ends with the participle, and the next search starts there
        let end = participle.end();
        pos = end;
        let matched = &text[start..end];
        let word = participle.as_str();
        if word != word.to_lowercase() || NOT_PARTICIPLES.contains(&word) {
            continue;
        }
        if word == "started" && matched.starts_with(['g', 'G']) {
            continue; // "to get started"
        }
        // "keeps the window from being resized": the subject is named, "being" is a gerund
        if matched.len() >= 5
            && matched[..5].eq_ignore_ascii_case("being")
            && !char_at(matched, 5).is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
            && GERUND_AFTER.is_match(&text[..start])
        {
            continue;
        }
        if IRREGULAR_PARTICIPLES.contains(&word)
            || (word.len() >= 4 && word.ends_with("ed") && lower_ascii_word(word, 4))
        {
            out.push(collapse_ws(matched));
        }
    }
    out
}

/// Nouns made of an action ("assembly", "setup") that a writer puts where the code should be: "Symbol assembly
/// assigns ids", not "`assembleSymbols` assigns ids". Besides these, words in -tion, -sion, -ment, -ance, -ence and
/// -ing count, except the concrete nouns of code in `CONCRETE_NOUNS`.
const ACTION_NOUNS: &[&str] = &[
    "assembly",
    "setup",
    "lookup",
    "dispatch",
    "discovery",
    "derivation",
    "removal",
    "retrieval",
    "renewal",
    "approval",
    "arrival",
    "dismissal",
    "disposal",
    "reversal",
    "withdrawal",
    "refusal",
    "analysis",
    "synthesis",
];
/// Nouns of code with an action ending: "Each function returns", "The option sets".
const CONCRETE_NOUNS: &[&str] = &[
    "function",
    "option",
    "section",
    "session",
    "version",
    "extension",
    "collection",
    "connection",
    "transaction",
    "permission",
    "partition",
    "position",
    "exception",
    "condition",
    "action",
    "application",
    "definition",
    "declaration",
    "expression",
    "notification",
    "subscription",
    "instruction",
    "annotation",
    "mutation",
    "migration",
    "question",
    "selection",
    "region",
    "station",
    "mention",
    "element",
    "argument",
    "document",
    "environment",
    "segment",
    "statement",
    "comment",
    "fragment",
    "moment",
    "payment",
    "component",
    "department",
    "instance",
    "sentence",
    "reference",
    "sequence",
    "preference",
    "difference",
    "presence",
    "distance",
    "balance",
    "interface",
    "evidence",
    "audience",
    "licence",
    "license",
    "fence",
    "string",
    "thing",
    "ring",
    "ping",
    "king",
    "wing",
    "sibling",
    "ceiling",
    "padding",
    "heading",
    "building",
    "binding",
    "mapping",
    "setting",
    "listing",
    "spring",
    "morning",
    "evening",
    "nothing",
    "something",
    "everything",
    "anything",
    "during",
    "ending",
    "meaning",
];
/// Whole names of mechanisms: "Rate limiting applies per user" names the thing, not an action that hides the code.
/// Only the two words together pass: "Job scheduling picks" or "Config loading reads" still hide the function.
const MECHANISM_NAMES: &[&str] = &[
    "rate limiting",
    "load balancing",
    "dependency injection",
    "lazy loading",
    "error handling",
    "garbage collection",
    "connection pooling",
    "content negotiation",
    "server rendering",
    "code splitting",
    "tree shaking",
    "hot reloading",
    "change detection",
];
/// First words that do not make a subject of the next: articles, owners, prepositions.
const NOT_SUBJECT_START: &[&str] = &[
    "the", "a", "an", "each", "every", "this", "that", "these", "those", "its", "their", "your",
    "our", "his", "her", "one", "no", "any", "some", "all", "both", "code", "during", "while",
    "when", "if", "after", "before", "on", "in", "at", "for", "with", "from", "to", "by", "as",
    "once", "until", "unless", "since", "where", "here", "there", "then", "now", "so", "but",
    "and", "or", "also",
];
/// A finite verb in -s after a subject: "assigns", "uses"; not "status" or "class".
fn verb_in_s(word: &str) -> bool {
    in_s(word) && !NOUNS_IN_S.contains(&word)
}
fn action_noun(word: &str) -> bool {
    let w = word.to_lowercase();
    ACTION_NOUNS.contains(&w.as_str())
        || (["tion", "sion", "ment", "ance", "ence", "ing"]
            .iter()
            .any(|end| w.ends_with(end))
            && utf16_len(&w) > 5
            && !CONCRETE_NOUNS.contains(&w.as_str()))
}

/// The made-up subject a sentence starts with, or `None`: a word and a noun of an action ("Graph derivation
/// combines ..."), or one of `ACTION_NOUNS` alone ("Discovery uses git ..."), then a verb in -s. A sentence that
/// starts with a verb (a box summary: "Adds a job"), an article, an owner or code names its subject. One word in
/// -ing or -tion alone is often a thing ("Configuration holds", "Accepting boundaries produce"), so it passes.
fn abstract_subject(masked: &str) -> Option<String> {
    // `(?![\p{L}\p{N}_'-])` at the end is the class after it, or the end
    static TWO: LazyLock<Regex> =
        LazyLock::new(|| js_re(r"^([A-Z][a-z]+)\s+([a-z]+)\s+([a-z]+)(?:$|[^\p{L}\p{N}_'-])"));
    static ONE: LazyLock<Regex> =
        LazyLock::new(|| js_re(r"^([A-Z][a-z]+)\s+([a-z]+)(?:$|[^\p{L}\p{N}_'-])"));
    let text = without_opening_marks(masked);
    let two = TWO.captures(text);
    let one = ONE.captures(text);
    let first = two.as_ref().or(one.as_ref())?.get(1)?.as_str();
    if NOT_SUBJECT_START.contains(&first.to_ascii_lowercase().as_str()) {
        return None;
    }
    if verb_in_s(&first.to_ascii_lowercase()) || first.ends_with("ly") || first.ends_with("es") {
        return None; // "Adds", "Finally"
    }
    if let Some(two) = &two {
        let phrase = format!("{} {}", &two[1], &two[2]);
        if action_noun(&two[2])
            && verb_in_s(&two[3])
            && !MECHANISM_NAMES.contains(&phrase.to_ascii_lowercase().as_str())
        {
            return Some(phrase);
        }
    }
    if let Some(one) = &one {
        if ACTION_NOUNS.contains(&one[1].to_ascii_lowercase().as_str()) && verb_in_s(&one[2]) {
            return Some(one[1].to_string());
        }
    }
    None
}

/// The main clause a sentence starts with: up to the first comma, semicolon, colon or dash, or the first word that
/// opens a clause of its own ("when the flag is set", "whose error is created"). A passive there hides who acts;
/// one in a condition after it often names a state.
fn main_clause(masked: &str) -> &str {
    static PUNCTUATION: LazyLock<Regex> = LazyLock::new(|| js_re(r"[,;:—–]|\s-{1,2}\s"));
    // the look-ahead is the class after the word, or the end, so that "when" gives way to "whenever"; the
    // look-behind is checked by hand
    static CLAUSE_WORD: LazyLock<Regex> = LazyLock::new(|| {
        js_re(
            r"(?i)(when|whenever|if|unless|after|before|once|until|while|whether|since|because|so|that|which|who|whose|where)(?:$|[^\p{L}\p{N}_'-])",
        )
    });
    // the leftmost place where one of the alternatives matches
    let punctuation = PUNCTUATION.find(masked).map(|m| m.start());
    let mut word = None;
    let mut pos = 0;
    while pos <= masked.len() {
        let Some(m) = CLAUSE_WORD.captures_at(masked, pos).and_then(|c| c.get(1)) else {
            break;
        };
        if punctuation.is_some_and(|p| p < m.start()) {
            break;
        }
        if !char_before(masked, m.start()).is_some_and(wordish) {
            word = Some(m.start());
            break;
        }
        pos = next_char(masked, m.start());
    }
    match (punctuation, word) {
        (Some(a), Some(b)) => &masked[..a.min(b)],
        (Some(a), None) | (None, Some(a)) => &masked[..a],
        (None, None) => masked,
    }
}

/// Dashes that join clauses: an em dash, or a spaced en dash or double hyphen.
static DASH: LazyLock<Regex> = LazyLock::new(|| js_re(r"—|\s[–-]{1,2}\s"));

/// `[\p{L}\p{N}_'’-]`: a word character for "we" and its forms.
fn we_wordish(c: char) -> bool {
    c == '’' || wordish(c)
}

/// "we", "our", "us", "let's" and their forms: the explainer speaking as a team the reader is not part of. The
/// look-behind and the look-ahead are checked by hand; group 1 is JavaScript's match.
static WE_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    js_re(
        r"(?i)(we|we're|we've|we'll|we'd|our|ours|ourselves|us|let's|let’s)(?:$|[^\p{L}\p{N}_'’-])",
    )
});

/// Every match of `WE_WORDS` in `text`: start and end.
fn we_words(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos <= text.len() {
        let Some(m) = WE_WORDS.captures_at(text, pos) else {
            break;
        };
        let Some(word) = m.get(1) else {
            break;
        };
        if char_before(text, word.start()).is_some_and(we_wordish) {
            pos = next_char(text, word.start());
            continue;
        }
        out.push((word.start(), word.end()));
        pos = word.end();
    }
    out
}

/// Words before a quote that report what the code says: the quote is the code's words.
static REPORTED: LazyLock<Regex> = LazyLock::new(|| {
    js_re(
        r"(?i-u:prints|logs|says|shows|returns|reads|writes|throws|raises|error|message|label|title|text|named|called|as)\s*$",
    )
});

static QUOTE: LazyLock<Regex> = LazyLock::new(|| js_re(r#""[^"\n]*"|“[^”\n]*”"#));
/// A one-word quote followed by these is a value or a name, not a scare quote (`"us" or "eu"`, `"robust" when`).
static VALUE_AFTER_QUOTE: LazyLock<Regex> = LazyLock::new(|| {
    js_re(
        r"^\s*(?:$|[.,;:!?)\]]|(?i:or|and|as|when|if|for|in|to|is|are|was)(?:$|[^\p{L}\p{N}_'-]))",
    )
});

/// Quoted text (a comment, an error message, a value) is the code's words, not the explainer's: a quote of two words
/// or more, one after a word that reports it (`prints "done"`), one in a list of quotes (`"a", "b"`), or one before
/// punctuation, the end, or a word such as "or", "and", "when" (`the mode "robust" when ...`). A one-word quote before
/// the word it modifies is a scare quote, the writer's own word (`The pool "manages" its connections`), and stays
/// checked.
fn without_quotes(text: &str) -> String {
    static QUOTE_BEFORE: LazyLock<Regex> = LazyLock::new(|| js_re(r#"["”],\s*$"#));
    static QUOTE_AFTER: LazyLock<Regex> = LazyLock::new(|| js_re(r#"^,\s*["“]"#));
    if !text.contains(['"', '“']) {
        return text.to_string();
    }
    let ranges: Vec<(usize, usize)> = QUOTE
        .find_iter(text)
        .filter(|q| {
            let at = q.start();
            let after = &text[q.end()..];
            let quoted = q.as_str();
            // `q.slice(1, -1)`: the quote marks are one character each
            let first = quoted.chars().next().map_or(0, char::len_utf8);
            let last = quoted.chars().next_back().map_or(0, char::len_utf8);
            let inside = if quoted.len() >= first + last {
                &quoted[first..quoted.len() - last]
            } else {
                ""
            };
            js_trim(inside).chars().any(crate::util::is_js_whitespace)
                || REPORTED.is_match(&text[..at])
                || VALUE_AFTER_QUOTE.is_match(after)
                || QUOTE_BEFORE.is_match(&text[..at])
                || QUOTE_AFTER.is_match(after)
        })
        .map(|q| (q.start(), q.end()))
        .collect();
    blank(text, &ranges)
}

/// Every quote masked, whatever its length: for checks that never read quoted words (we-voice, absolute words).
fn without_any_quotes(text: &str) -> String {
    if !text.contains(['"', '“']) {
        return text.to_string();
    }
    let ranges: Vec<(usize, usize)> = QUOTE
        .find_iter(text)
        .map(|q| (q.start(), q.end()))
        .collect();
    blank(text, &ranges)
}

/// Tool words that are also everyday words of code (a list node, an edge server, a regex anchor): checked in tours
/// only, where the reader follows the guide. Element summaries and details describe code, which may have nodes and
/// edges of its own.
const TOUR_ONLY_TOOL_WORDS: &[&str] = &[
    "node", "nodes", "edge", "edges", "anchor", "anchors", "anchored",
];
/// Outside tours, a text describes code, and these are everyday words of code too (an SQL upsert, an LLM client, npm
/// provenance, a call site): checked in tours only.
const CODE_TOOL_WORDS: &[&str] = &[
    "upsert",
    "upserts",
    "llm",
    "provenance",
    "call-site",
    "call-sites",
];

/// `XPL_SENSE[word]`: outside tours, the other tool words count only where they mean xpl's parts: a stub box, a
/// ghost arrow, an authored overlay, anchor evidence. A gRPC stub, an error overlay or the evidence of a court case
/// pass.
struct XplSense {
    before: Option<&'static Regex>,
    after: Option<&'static Regex>,
}

static STUB_AFTER: LazyLock<Regex> =
    LazyLock::new(|| js_re(r"^[\s-]*(?i-u:box|boxes|arrows?|policy|policies|maps?|mode)\b"));
static GHOST_AFTER: LazyLock<Regex> =
    LazyLock::new(|| js_re(r"^[\s-]*(?i-u:box|boxes|arrows?|policy|policies|maps?)\b"));
static OVERLAY_BEFORE: LazyLock<Regex> =
    LazyLock::new(|| js_re(r"\b(?i-u:authored|edge|arrow|stored)[\s-]+$"));
static EVIDENCE_BEFORE: LazyLock<Regex> =
    LazyLock::new(|| js_re(r"\b(?i-u:source|anchor|code-link|answer)[\s-]+$"));

/// `xplSense(word)`: the sense of a tool word, its plural `s` dropped.
fn xpl_sense(word: &str) -> Option<XplSense> {
    match word.strip_suffix('s').unwrap_or(word) {
        "stub" => Some(XplSense {
            before: None,
            after: Some(&STUB_AFTER),
        }),
        "ghost" => Some(XplSense {
            before: None,
            after: Some(&GHOST_AFTER),
        }),
        "overlay" => Some(XplSense {
            before: Some(&OVERLAY_BEFORE),
            after: None,
        }),
        "evidence" => Some(XplSense {
            before: Some(&EVIDENCE_BEFORE),
            after: None,
        }),
        _ => None,
    }
}

/// Words of a diagram: a sentence with one of them talks about the guide's map. The nouns with a determiner only:
/// "maps its methods" is a verb, and code draws boxes of its own ("draws a box around the error").
static MAP_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    js_re(r"\b(?:(?i-u:this|the|a|each|its) (?i-u:map|diagram)|(?i-u:boxes|arrows?))\b")
});
/// The sentence of `text` that holds `index`.
fn plain_sentence_at(text: &str, index: usize) -> &str {
    static STOP: LazyLock<Regex> = LazyLock::new(|| js_re(r"\.(?:\s|$)|\n"));
    // `text.lastIndexOf(". ", index)` and `text.lastIndexOf("\n", index)`: the last one that starts at `index` or
    // before
    let last_from = |needle: &str| -> Option<usize> {
        let limit = (index + needle.len()).min(text.len());
        let limit = (limit..=text.len())
            .find(|&at| text.is_char_boundary(at))
            .unwrap_or(text.len());
        text[..limit].rfind(needle).filter(|&at| at <= index)
    };
    let start = match (last_from(". "), last_from("\n")) {
        (None, None) => 0,
        (a, b) => a.max(b).map_or(0, |at| at + 1),
    };
    let stop = STOP.find(&text[index..]).map(|m| index + m.start());
    &text[start..stop.unwrap_or(text.len())]
}
/// A test double is a stub too: "stub" passes in a text about tests.
static TEST_CONTEXT: LazyLock<Regex> =
    LazyLock::new(|| js_re(r"\b(?i-u:tests?|testing|mocks?|fakes?|fixtures?|spy|spies)\b"));

static TOOL_PATTERNS: LazyLock<Vec<PhrasePattern>> = LazyLock::new(|| {
    TOOL_WORDS
        .iter()
        .map(|&(phrase, _)| PhrasePattern {
            phrase,
            body: word_pattern(phrase, false),
        })
        .collect()
});
/// Words around "edge" that make it plain English: an edge case, the leading edge.
static EDGE_AFTER: LazyLock<Regex> = LazyLock::new(|| js_re(r"^[\s-]*cases?(?:$|\P{L})"));
const EDGE_BEFORE: &[&str] = &[
    "leading", "trailing", "cutting", "rising", "falling", "sharp",
];

/// Why `title` looks like code, or `None`: a call (`f(`), an identifier with `_`, a dotted name (`a.b`), a
/// `#` inside a name, operators or brackets of code, a code keyword first (`return x`), or one camelCase /
/// PascalCase identifier. Backticks are ignored (their content counts). `PR #3472`, `e.g.` and `Node.js` are fine.
pub fn code_like(title: &str) -> Option<&'static str> {
    static CALL: LazyLock<Regex> = LazyLock::new(|| js_re(r"[\p{L}\p{N}_$]\("));
    static UNDERSCORE: LazyLock<Regex> =
        LazyLock::new(|| js_re(r"[A-Za-z0-9]_+[A-Za-z0-9]|(?:^|[^A-Za-z0-9_])_+[A-Za-z]"));
    // the look-behind `(?<![\w.])` is checked by hand
    static DOTTED: LazyLock<Regex> =
        LazyLock::new(|| js_re(r"([A-Za-z_$][A-Za-z0-9_$]*)\.([A-Za-z_$][A-Za-z0-9_$]*)"));
    static CAPITALIZED: LazyLock<Regex> = LazyLock::new(|| js_re(r"^[A-Z][a-z]+$"));
    static HASH: LazyLock<Regex> =
        LazyLock::new(|| js_re(r"[A-Za-z0-9_]#[A-Za-z0-9_]|(?:^|\s)#[A-Za-z_]"));
    static OPERATORS: LazyLock<Regex> =
        LazyLock::new(|| js_re(r#"===|!==|==|!=|=>|::|&&|\|\||\[["'0-9]|[{}]"#));
    static KEYWORD: LazyLock<Regex> = LazyLock::new(|| {
        js_re(r"^(?:return|raise|throw|await|yield|except|catch|def|function|const|let|var)\s+\S")
    });
    static IDENTIFIER: LazyLock<Regex> = LazyLock::new(|| js_re(r"^[A-Za-z_$][A-Za-z0-9_$]*$"));
    static LOWER_CAMEL: LazyLock<Regex> = LazyLock::new(|| js_re(r"^[a-z]+[A-Z]"));
    static HUMP: LazyLock<Regex> = LazyLock::new(|| js_re(r"[a-z][A-Z]"));
    let text = plain_text(title);
    if text.is_empty() {
        return None;
    }
    if CALL.is_match(&text) {
        return Some("a call");
    }
    if UNDERSCORE.is_match(&text) {
        return Some("an identifier with _");
    }
    let mut pos = 0;
    while pos <= text.len() {
        let Some(m) = DOTTED.captures_at(&text, pos) else {
            break;
        };
        let Some(whole) = m.get(0) else {
            break;
        };
        if char_before(&text, whole.start())
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        {
            pos = next_char(&text, whole.start());
            continue;
        }
        pos = whole.end();
        let pair = format!("{}.{}", &m[1], &m[2]).to_ascii_lowercase();
        if pair == "e.g" || pair == "i.e" {
            continue;
        }
        if CAPITALIZED.is_match(&m[1]) && &m[2] == "js" {
            continue; // Node.js, Vue.js
        }
        return Some("a dotted name");
    }
    if HASH.is_match(&text) {
        return Some("a # inside a name");
    }
    if OPERATORS.is_match(&text) {
        return Some("code operators or brackets");
    }
    if KEYWORD.is_match(&text) {
        return Some("a code keyword");
    }
    // one identifier: with _ or $, lowerCamelCase (parseAccept), or PascalCase of three parts or more
    // (ServerErrorMiddleware); two-part PascalCase words are often names of things (WebSocket, GitHub)
    if IDENTIFIER.is_match(&text)
        && !CAMEL_WORDS.contains(&text.as_str())
        && (text.contains(['_', '$'])
            || LOWER_CAMEL.is_match(&text)
            || HUMP.find_iter(&text).count() >= 2)
    {
        return Some("a single identifier");
    }
    if CODE_LITERALS.contains(&text.as_str()) {
        return Some("a code literal");
    }
    None
}

/// Why a title or a label looks like code (see `code_like`). Code in backticks inside a title with at least two
/// plain words around it is a deliberate mention ("How `Host.matches` reads the header"): only the plain words
/// count then. A title that is all code, backticked or not, is checked whole.
pub fn code_like_title(title: &str) -> Option<&'static str> {
    let masked = mask(title);
    let rest = without_code(&masked.text);
    if !masked.spans.is_empty() && words(&rest).len() >= 2 {
        return code_like(&rest);
    }
    code_like(title)
}

/// Words that carry no content, left out when two sentences are compared.
const STOP_WORDS: &[&str] = &[
    "a", "an", "the", "is", "are", "was", "were", "be", "been", "being", "of", "to", "in", "on",
    "at", "by", "for", "with", "and", "or", "but", "so", "as", "it", "its", "it's", "this", "that",
    "these", "those", "than", "then", "now", "from", "into", "not", "no", "do", "does", "did",
    "has", "have", "had", "can", "will", "would", "may", "might", "must", "there", "here", "which",
    "who", "what", "when", "where", "how", "also", "only", "just", "still", "each", "one", "same",
];

/// The content words of a sentence, code included (without backticks and punctuation), lowercase.
fn content_words(masked: &str, spans: &[String]) -> Vec<String> {
    let lower = plain_text(&unmask(masked, spans)).to_lowercase();
    // `.replace(/[^\p{L}\p{N}]+/gu, " ").trim().split(" ")`
    let mut out = Vec::new();
    let mut word = String::new();
    for c in lower.chars() {
        if is_letter(c) || is_number(c) {
            word.push(c);
        } else if !word.is_empty() {
            out.push(std::mem::take(&mut word));
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out.retain(|w| !STOP_WORDS.contains(&w.as_str()));
    out
}

/// Does note sentence `a` repeat summary sentence `b`? The same content words (normalized), or at least
/// `repeat_share` of a's content words (and `repeat_min_words` of them) found in b.
fn repeats(a: &[String], b: &[String]) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    let set_a: IndexSet<&String> = a.iter().collect();
    if set_a.len() < LINT_LIMITS.repeat_min_words {
        return false;
    }
    let set_b: HashSet<&String> = b.iter().collect();
    let common = set_a.iter().filter(|w| set_b.contains(*w)).count();
    common as f64 / set_a.len() as f64 >= LINT_LIMITS.repeat_share
}

/// A word without its plural or possessive ending: "servers" -> "server", "classes" -> "class", "ky's" -> "ky".
fn stem(word: &str) -> String {
    let lower = word.to_lowercase();
    let w = lower
        .strip_suffix("'s")
        .or_else(|| lower.strip_suffix("’s"))
        .unwrap_or(&lower);
    let len = utf16_len(w);
    if len > 4 && w.ends_with("ies") {
        return format!("{}y", &w[..w.len() - 3]);
    }
    if len > 4
        && ["sses", "xes", "ches", "shes"]
            .iter()
            .any(|end| w.ends_with(end))
    {
        return w[..w.len() - 2].to_string();
    }
    if len > 3 && w.ends_with('s') {
        // `/[^su]s$/`: the character before the `s` is neither
        let before = w[..w.len() - 1].chars().next_back();
        if before.is_some_and(|c| c != 's' && c != 'u') {
            return w[..w.len() - 1].to_string();
        }
    }
    w.to_string()
}

/// The stems of the words of `text` (letters, digits and `_`; `nodes.findEdge` is two words).
fn stems(text: &str) -> Vec<String> {
    static WORD: LazyLock<Regex> = LazyLock::new(|| js_re(r"[\p{L}\p{N}_]+(?:['’]s)?"));
    WORD.find_iter(text).map(|m| stem(m.as_str())).collect()
}

/// Does `text` name `name`? Its words, in order, with the same stems, case-insensitive: "web server" names "Web
/// servers", "findEdge" names "findEdge" and "the parsers" names "Parser". Backticks do not matter.
fn names(text: &str, name: &str) -> bool {
    // a short code name (`` `Pop` ``, see `names_of`) names the part only as code, in backticks
    if name.starts_with('`') {
        return text.contains(name);
    }
    let want = stems(name);
    if want.is_empty() {
        return false;
    }
    let have = stems(text);
    have.windows(want.len())
        .any(|window| window == want.as_slice())
}

/// The evidence next to a text, for `absolute-word`. `anchored`: the text belongs to an element with anchors (the
/// code that proves the claim is one click away). `names`: the names of the anchored parts a tour step focuses; a
/// claim in a sentence that names one of them points at its evidence.
#[derive(Clone, Debug, Default)]
struct Evidence {
    anchored: bool,
    names: Vec<String>,
    /// The text is a tour's, in an explainer of a change: a claim about what the change changes ("only download
    /// progress changes") has the diff as its evidence, which the explainer holds and `change-not-shown` puts on the
    /// tour, file by file.
    change: bool,
}

/// "a job that", "an input that fails": the absolute word describes an example input, not the code. (The
/// look-behind `(?<![\p{L}])` is checked by hand.)
static HYPOTHETICAL_BEFORE: LazyLock<Regex> = LazyLock::new(|| {
    js_re(
        r"(?i)(?:a|an|any)\s+(?:job|input|request|message|task|item|value|event|record|entry|user|payload|row|key|file)s?\s+(?:that|which|who)\s+(?:[\p{L}-]+\s+)?$",
    )
});

fn hypothetical_before(text: &str) -> bool {
    let mut pos = 0;
    while pos <= text.len() {
        let Some(m) = HYPOTHETICAL_BEFORE.find_at(text, pos) else {
            return false;
        };
        if !char_before(text, m.start()).is_some_and(is_letter) {
            return true;
        }
        pos = next_char(text, m.start());
        if m.start() >= text.len() {
            return false;
        }
    }
    false
}

/// Words that make a sentence about what a change changes.
static CHANGE_WORDS: LazyLock<Regex> =
    LazyLock::new(|| js_re(r"\b(?i-u:chang(?:e|es|ed|ing)|unchanged|differ(?:s|ent|ently)?)\b"));

/// The sentence around `index` in a masked text, its code back in.
fn sentence_at(text: &str, spans: &[String], index: usize) -> String {
    static BOUNDARY: LazyLock<Regex> = LazyLock::new(|| js_re(r"[.!?]\s|\n\s*\n"));
    static END: LazyLock<Regex> = LazyLock::new(|| js_re(r"[.!?](?:\s|$)|\n\s*\n"));
    let start = BOUNDARY
        .find_iter(&text[..index])
        .last()
        .map_or(0, |m| m.start() + 1);
    let end = END.find(&text[index..]).map(|m| index + m.start());
    // `text.slice(start, end)`: an end before the start gives ""
    let end = end.unwrap_or(text.len());
    unmask(if start <= end { &text[start..end] } else { "" }, spans)
}

/// Is the sentence around `index` (in a masked text) its own evidence: it names one of `names`, or a change.
fn proved_by(text: &str, spans: &[String], index: usize, evidence: &Evidence) -> bool {
    if evidence.names.is_empty() && !evidence.change {
        return false;
    }
    let sentence = sentence_at(text, spans, index);
    if evidence.change && CHANGE_WORDS.is_match(&sentence) {
        return true;
    }
    evidence.names.iter().any(|name| names(&sentence, name))
}

// ─── The checks ─────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default)]
struct ProseOptions {
    evidence: Evidence,
    /// How many more sentences the field may hold (a tour summary has a cap): when there is no room, a long sentence
    /// is to be shortened, not split, so that one fix does not trip `tour-summary`.
    sentence_room: Option<i64>,
    /// The text is the summary of an element or a step, which sits next to its label: "It" may start sentence 2 when
    /// sentence 1 names the thing, and one passive in sentence 1 is a finding.
    summary: bool,
}

/// The place of a finding: its element, its kind, the view of a step, and the field.
#[derive(Clone, Debug)]
struct Where {
    element_id: String,
    kind: LintElementKind,
    view: Option<String>,
    field: String,
    /// The TypeScript object got its `view` after its `field` (see `LintFinding::view_after_field`).
    view_after_field: bool,
}

impl Where {
    fn new(element_id: impl Into<String>, kind: LintElementKind, field: impl Into<String>) -> Self {
        Where {
            element_id: element_id.into(),
            kind,
            view: None,
            field: field.into(),
            view_after_field: false,
        }
    }

    /// `{ elementId, kind, view, field }`.
    fn in_view(
        element_id: impl Into<String>,
        kind: LintElementKind,
        view: Option<String>,
        field: impl Into<String>,
    ) -> Self {
        Where {
            view,
            ..Where::new(element_id, kind, field)
        }
    }

    /// `{ ...where, field }`: the same place, another field (the key keeps its place).
    fn field(&self, field: impl Into<String>) -> Self {
        Where {
            field: field.into(),
            ..self.clone()
        }
    }
}

struct Linter {
    findings: Vec<LintFinding>,
    checked: i64,
    /// Stems of the words in the labels and ids of the explainer's boxes and concepts and of what its views show: a
    /// tool word among them is the code's own word (`tool-word`).
    own_words: HashSet<String>,
    /// The labels of the guide's boxes and concepts, lower case: `abstract-subject` lets a text start with one.
    labels: Vec<String>,
}

impl Linter {
    fn new(own_words: HashSet<String>, labels: Vec<String>) -> Self {
        Linter {
            findings: Vec::new(),
            checked: 0,
            own_words,
            labels,
        }
    }

    /// Does `phrase` ("Rate limiting") start like a label of the guide ("Rate limiter", "rate limiting")?
    fn names_label(&self, phrase: &str) -> bool {
        let lower = phrase.to_lowercase();
        let want = split_ws(&lower);
        // `a.slice(0, 5) === b.slice(0, 5)`, in UTF-16 units
        let close = |a: &str, b: &str| a.encode_utf16().take(5).eq(b.encode_utf16().take(5));
        self.labels.iter().any(|label| {
            let have = split_ws(label);
            want.iter()
                .enumerate()
                .all(|(i, w)| have.get(i).is_some_and(|h| close(w, h)))
        })
    }

    fn add(
        &mut self,
        place: &Where,
        rule: LintRule,
        quote: String,
        message: String,
        hint: impl Into<String>,
    ) {
        self.findings.push(LintFinding {
            rule,
            severity: None,
            element_id: place.element_id.clone(),
            kind: place.kind,
            view: place.view.clone(),
            field: place.field.clone(),
            quote,
            message,
            hint: hint.into(),
            ids: None,
            view_after_field: place.view_after_field,
        });
    }

    /// Filler and absolute words of a masked text: one finding per rule and field. The code spans stay as
    /// placeholders, which no word pattern matches, so code is left out and the word before a match can be code.
    fn words(&mut self, place: &Where, masked: &Masked, evidence: &Evidence) {
        static ONLY_NEXT: LazyLock<Regex> = LazyLock::new(|| js_re(r"^\s+([A-Za-z]+)"));
        static WORD_BEFORE: LazyLock<Regex> = LazyLock::new(|| js_re(r"([A-Za-z]+)\s+$"));
        let text = masked.text.as_str();
        // the index into the masked text, moved to the same place in the text with its code back in
        let whole = unmask(text, &masked.spans);
        let quote_at = |index: usize| {
            excerpt_at(
                &whole,
                utf16_len(&unmask(&text[..index], &masked.spans)),
                LINT_LIMITS.quote_chars,
            )
        };
        let mut fillers: Vec<(&'static str, usize)> = Vec::new();
        let mut taken: Vec<(usize, usize)> = Vec::new();
        // quoted text (an error message, a log line) is the code's words: same length, so indexes stay valid
        let unquoted = without_quotes(text);
        for pattern in FILLER_PATTERNS.iter() {
            let phrase = pattern.phrase;
            for (from, to) in word_matches(&pattern.body, &unquoted) {
                if taken.iter().any(|&(a, b)| from < b && to > a) {
                    continue;
                }
                if CLAUSE_START_FILLERS.contains(&phrase)
                    && token_before(text, from) != Before::Start
                {
                    continue;
                }
                let key = phrase.to_lowercase();
                if filler_unless_before(&key).is_some_and(|re| re.is_match(&text[to..])) {
                    continue;
                }
                if filler_only_before(&key).is_some_and(|re| !re.is_match(&text[to..])) {
                    continue;
                }
                taken.push((from, to));
                fillers.push((phrase, from));
            }
        }
        self.we_voice(place, text, &quote_at);
        self.tool_words(place, text, &quote_at);
        if !fillers.is_empty() {
            fillers.sort_by_key(|&(_, index)| index);
            let unique: IndexSet<&str> = fillers.iter().map(|&(phrase, _)| phrase).collect();
            self.add(
                place,
                LintRule::FillerWord,
                quote_at(fillers[0].1),
                format!(
                    "{}: marketing or filler",
                    quoted_list(unique.iter().copied())
                ),
                unique
                    .iter()
                    .map(|w| format!("\"{w}\": {}", filler_hint(w).unwrap_or("undefined")))
                    .collect::<Vec<_>>()
                    .join("; "),
            );
        }
        let mut absolutes: Vec<(String, usize)> = Vec::new();
        // a quoted word is the code's (a test name, a value), not a claim of the guide
        let plain_words = without_any_quotes(&without_idioms(text));
        for pattern in ABSOLUTE_PATTERNS.iter() {
            let word = pattern.phrase;
            for (index, end) in word_matches(&pattern.body, &plain_words) {
                if COUNTED.contains(&word) && COUNT_AFTER.is_match(&text[end..]) {
                    continue;
                }
                if word == "only" {
                    let next = ONLY_NEXT.captures(&text[end..]).and_then(|c| c.get(1));
                    if next.is_some_and(|next| {
                        CONDITION_AFTER_ONLY.contains(&next.as_str().to_ascii_lowercase().as_str())
                    }) {
                        continue;
                    }
                    if !claims_only(text, index, end) {
                        continue;
                    }
                }
                if word == "all" && closes_named_list(text, index, end) {
                    continue;
                }
                if word == "everything" {
                    if let Before::Word(before) = token_before(text, index) {
                        if POSITION_BEFORE_EVERYTHING.contains(&before.as_str()) {
                            continue;
                        }
                    }
                }
                let before = WORD_BEFORE.captures(&text[..index]).and_then(|c| c.get(1));
                if before.is_some_and(|before| {
                    NOT_ABSOLUTE_AFTER.contains(&before.as_str().to_ascii_lowercase().as_str())
                }) {
                    continue;
                }
                // an input made up to show a case ("a job that fails every attempt")
                if hypothetical_before(&text[..index]) {
                    continue;
                }
                if evidence.anchored || proved_by(text, &masked.spans, index, evidence) {
                    continue;
                }
                absolutes.push((plain_words[index..end].to_lowercase(), index));
            }
        }
        if !absolutes.is_empty() {
            absolutes.sort_by_key(|(_, index)| *index);
            let unique: IndexSet<&str> = absolutes.iter().map(|(word, _)| word.as_str()).collect();
            self.add(
                place,
                LintRule::AbsoluteWord,
                quote_at(absolutes[0].1),
                format!(
                    "{}: an absolute claim that needs evidence{}",
                    quoted_list(unique.iter().copied()),
                    if unique.contains("only") {
                        " (\"only\" that opens a clause, follows \"the\" or comes before \"by\" says nothing else does it)"
                    } else {
                        ""
                    }
                ),
                if place.kind == LintElementKind::TourStep {
                    "check every case in the code, then name the part the step focuses in the same sentence, by its box label in plain words (its anchors are the evidence; a code name counts toward code-heavy); or narrow the claim (name the places, add the condition)"
                } else {
                    "check every case in the code and anchor it (an element with anchors may say it), or narrow the claim (name the places, add the condition)"
                },
            );
        }
    }

    /// `we-voice`: "we", "our", "us" or "let's" outside code spans and quotes ("US" is a place).
    fn we_voice(&mut self, place: &Where, text: &str, quote_at: &dyn Fn(usize) -> String) {
        static NUMBER_BEFORE: LazyLock<Regex> = LazyLock::new(|| js_re(r"[0-9]\s*$"));
        // quoted text is never the guide's voice: "us" may be a region code, "we" a word the code prints
        let plain = without_any_quotes(text);
        // "US" is a place; "us" after a number is microseconds ("1000 us")
        let found: Vec<(usize, usize)> = we_words(&plain)
            .into_iter()
            .filter(|&(start, end)| {
                let word = &plain[start..end];
                word != "US"
                    && !(word.to_lowercase() == "us" && NUMBER_BEFORE.is_match(&plain[..start]))
            })
            .collect();
        let Some(&(first, _)) = found.first() else {
            return;
        };
        let unique: IndexSet<String> = found
            .iter()
            .map(|&(start, end)| plain[start..end].to_lowercase().replacen('’', "'", 1))
            .collect();
        self.add(
            place,
            LintRule::WeVoice,
            quote_at(first),
            format!(
                "{}: the guide speaks as a team the reader is not part of",
                quoted_list(unique.iter().map(String::as_str))
            ),
            "name who does it (\"the runner retries\", \"the authors chose ...\"), or write to the reader as \"you\"",
        );
    }

    /// `tool-word`: xpl's own words in reader text, unless the explainer's boxes or concepts name the code that way.
    /// Tours speak about the guide, so every tool word counts there; other texts describe code, where only the senses
    /// that belong to xpl count (`XPL_SENSE`). Quoted text is the code's.
    fn tool_words(&mut self, place: &Where, text: &str, quote_at: &dyn Fn(usize) -> String) {
        let mut found: Vec<(&'static str, usize)> = Vec::new();
        let tour = matches!(
            place.kind,
            LintElementKind::Tour | LintElementKind::TourStep
        );
        let plain = without_quotes(text);
        for pattern in TOOL_PATTERNS.iter() {
            let word = pattern.phrase;
            if self.own_words.contains(&stem(word)) {
                continue;
            }
            if !tour && (TOUR_ONLY_TOOL_WORDS.contains(&word) || CODE_TOOL_WORDS.contains(&word)) {
                continue;
            }
            if word.starts_with("stub") && TEST_CONTEXT.is_match(text) {
                continue;
            }
            let sense = if tour { None } else { xpl_sense(word) };
            for (start, end) in word_matches(&pattern.body, &plain) {
                if let Some(sense) = &sense {
                    let before = sense.before.is_some_and(|re| re.is_match(&plain[..start]));
                    let after = sense.after.is_some_and(|re| re.is_match(&plain[end..]));
                    // "the stubs show code outside this map": the sentence is about the map, so it means xpl's part
                    let map = sense.after.is_some()
                        && MAP_WORDS.is_match(plain_sentence_at(&plain, start));
                    if !before && !after && !map {
                        continue;
                    }
                }
                if word.starts_with("edge") {
                    let before = token_before(text, start);
                    if EDGE_AFTER.is_match(&text[end..]) {
                        continue;
                    }
                    if let Before::Word(before) = before {
                        if EDGE_BEFORE.contains(&before.as_str()) {
                            continue;
                        }
                    }
                }
                found.push((word, start));
            }
        }
        if found.is_empty() {
            return;
        }
        found.sort_by_key(|&(_, index)| index);
        let unique: IndexSet<&str> = found.iter().map(|&(word, _)| word).collect();
        let message = if unique.len() == 1 {
            format!("\"{}\": a word of the tool, not of the code", unique[0])
        } else {
            format!(
                "{}: words of the tool, not of the code",
                quoted_list(unique.iter().copied())
            )
        };
        self.add(
            place,
            LintRule::ToolWord,
            quote_at(found[0].1),
            message,
            unique
                .iter()
                .map(|w| format!("\"{w}\": {}", tool_word_hint(w).unwrap_or("undefined")))
                .collect::<Vec<_>>()
                .join("; "),
        );
    }

    /// `TODO` (as a word, outside code spans) left in a text: `xpl draft` puts `TODO: <what to write>` in every text a
    /// person must write. One error-level finding per field.
    fn todos(&mut self, place: &Where, value: Option<&str>) {
        let Some(value) = value else {
            return;
        };
        if !value.contains("TODO") {
            return;
        }
        let masked = mask(value);
        let found = todo_words(&masked.text);
        let Some(&first) = found.first() else {
            return;
        };
        let text = unmask(&masked.text, &masked.spans).replace('\n', " ");
        let at = utf16_len(&unmask(&masked.text[..first], &masked.spans));
        self.findings.push(LintFinding {
            rule: LintRule::TodoLeft,
            severity: Some(LintSeverity::Error),
            element_id: place.element_id.clone(),
            kind: place.kind,
            view: place.view.clone(),
            field: place.field.clone(),
            quote: excerpt_at(&text, at, LINT_LIMITS.quote_chars),
            message: format!(
                "{} left: text nobody has written yet",
                plural(found.len(), "TODO placeholder", None)
            ),
            hint: "write what the TODO asks for, check it against the code, and remove the TODO"
                .to_string(),
            ids: None,
            view_after_field: place.view_after_field,
        });
    }

    /// A title: code-like, placeholder, filler and absolute words, and passive voice outside a label.
    fn title(&mut self, place: &Where, title: Option<&str>, evidence: &Evidence) {
        static QUESTION: LazyLock<Regex> =
            LazyLock::new(|| js_re(r"^\s*(?i-u:how|why|what|when|where|which)\b"));
        let Some(title) = title else {
            return;
        };
        if js_trim(title).is_empty() {
            return;
        }
        self.checked += 1;
        // a draft's TODO names the code it asks about (todo-left reports it): judged once it is written
        let why = if has_todo(title) {
            None
        } else {
            code_like_title(title)
        };
        if let Some(why) = why {
            self.add(
                place,
                LintRule::CodeTitle,
                excerpt(title),
                format!("looks like code ({why})"),
                "name what happens in plain words (\"The router picks the first match\"); keep identifiers in the text below",
            );
        }
        if PLACEHOLDER.is_match(&plain_text(title)) {
            self.add(
                place,
                LintRule::PlaceholderTitle,
                excerpt(title),
                "a placeholder, not a title".to_string(),
                "say what this part is about (\"Matching drops rejected types\")",
            );
        }
        let masked = mask(title);
        let count = words(&masked.text).len();
        // a draft's TODO title is hint text (todo-left reports it), judged once it is written
        if count > LINT_LIMITS.title_words && !has_todo(title) {
            self.add(
                place,
                LintRule::LongTitle,
                excerpt(title),
                format!(
                    "{count} words (a title takes at most {})",
                    LINT_LIMITS.title_words
                ),
                "keep a title near 8 words that state one fact; put the rest in the text below",
            );
        }
        if todo_at(&masked).is_some() {
            return;
        }
        self.words(place, &masked, evidence);
        // a title or heading is the sentence a reader keeps: one passive in its main clause hides who acts.
        // A label names a thing ("Jobs that are retried"), and a question title ("How a failed job is retried",
        // writing.md's example) puts its clause under "How": neither is judged.
        let passive = if place.field == "label" || QUESTION.is_match(&masked.text) {
            Vec::new()
        } else {
            passives(main_clause(&masked.text))
        };
        if let Some(first) = passive.first() {
            self.add(
                place,
                LintRule::PassiveVoice,
                excerpt(title),
                format!("a passive clause (\"{first}\") in a title: who does it?"),
                "name who does it: \"The CLI parses the patch\", not \"The patch is parsed\"",
            );
        }
    }

    /// A title or a label, which the viewer shows as plain text: markdown marks in it (outside code spans) would show
    /// as-is. `count`: count the field as checked (when no other check reads it).
    fn plain(&mut self, place: &Where, value: Option<&str>, count: bool) {
        let Some(value) = value else {
            return;
        };
        if js_trim(value).is_empty() {
            return;
        }
        if count {
            self.checked += 1;
        }
        let found = find_marks(value, MARKDOWN_MARKS);
        let Some(first) = found.first() else {
            return;
        };
        self.add(
            place,
            LintRule::MarkdownInPlain,
            excerpt_at(value, first.at, LINT_LIMITS.quote_chars),
            format!(
                "markdown ({}) in a {}, which the viewer shows as plain text: the marks show as-is",
                found.iter().map(|f| f.name).collect::<Vec<_>>().join(", "),
                place.field
            ),
            "write it as plain text (backticks around code are fine); markdown works in summaries, step notes and details",
        );
    }

    /// `long-summary`: the summary of an element or a step over `element_summary_sentences` sentences or
    /// `element_summary_words` words. A draft's TODO is judged once it is written.
    fn summary_length(&mut self, place: &Where, value: Option<&str>) {
        let Some(value) = value else {
            return;
        };
        if js_trim(value).is_empty() || has_todo(value) {
            return;
        }
        let masked = mask(value);
        let count = sentences(&masked.text).len();
        let word_count = words(&masked.text).len();
        if count <= LINT_LIMITS.element_summary_sentences
            && word_count <= LINT_LIMITS.element_summary_words
        {
            return;
        }
        self.add(
            place,
            LintRule::LongSummary,
            excerpt(value),
            format!(
                "{}, {word_count} words (a summary takes at most {} sentences and {} words)",
                plural(count, "sentence", None),
                LINT_LIMITS.element_summary_sentences,
                LINT_LIMITS.element_summary_words
            ),
            "say what the part is for in 1-2 sentences; move the cases into `detail`, a concept or a tour step. \
             Rewrite the summary whole when the code changes: do not append a sentence per change",
        );
    }

    /// `long-detail`: a paragraph (or list item) of a `detail` over `detail_paragraph_words` words.
    fn detail_length(&mut self, place: &Where, value: Option<&str>) {
        let Some(value) = value else {
            return;
        };
        if js_trim(value).is_empty() || has_todo(value) {
            return;
        }
        let masked = mask(value);
        let long: Vec<(String, usize)> = paragraphs(&masked.text)
            .into_iter()
            .map(|text| {
                let count = words(&text).len();
                (text, count)
            })
            .filter(|(_, count)| *count > LINT_LIMITS.detail_paragraph_words)
            .collect();
        let Some((first, _)) = long.first() else {
            return;
        };
        let longest = long.iter().map(|(_, count)| *count).max().unwrap_or(0);
        self.add(
            place,
            LintRule::LongDetail,
            excerpt(&unmask(first, &masked.spans)),
            if long.len() == 1 {
                format!(
                    "a paragraph of {longest} words (more than {})",
                    LINT_LIMITS.detail_paragraph_words
                )
            } else {
                format!(
                    "{} paragraphs of more than {} words (the longest: {longest})",
                    long.len(),
                    LINT_LIMITS.detail_paragraph_words
                )
            },
            "give each paragraph one point (a blank line between them), or make a list",
        );
    }

    /// The `summary` of an element or a step: inline markdown (code spans, bold, emphasis) is fine, a heading line or
    /// a link is not.
    fn summary_marks(&mut self, place: &Where, value: Option<&str>) {
        let Some(value) = value else {
            return;
        };
        if js_trim(value).is_empty() {
            return;
        }
        let found = find_marks(value, &BLOCK_MARKS);
        let Some(first) = found.first() else {
            return;
        };
        let names: Vec<&str> = found
            .iter()
            .map(|f| {
                if f.name == "# heading" {
                    "a heading line"
                } else {
                    "a link"
                }
            })
            .collect();
        self.add(
            place,
            LintRule::MarkdownInSummary,
            excerpt_at(value, first.at, LINT_LIMITS.quote_chars),
            format!(
                "{} in a summary: the viewer shows a summary inline, next to the code, where a # shows as-is and a link leads away",
                names.join(" and ")
            ),
            "keep a summary to one or two plain sentences (code spans, bold and emphasis are fine); \
             put headings and links in the `detail`",
        );
    }

    /// Prose: sentence length, bare "It"/"This", filler and absolute words.
    fn prose(&mut self, place: &Where, value: Option<&str>, opts: &ProseOptions) -> Option<Masked> {
        let value = value?;
        if js_trim(value).is_empty() {
            return None;
        }
        self.checked += 1;
        let masked = mask(value);
        // a draft's text (todo-left reports it) is judged once it is written
        if todo_at(&masked).is_some() {
            return Some(masked);
        }
        let list = sentences(&masked.text);
        let counts: Vec<usize> = list.iter().map(|s| words(s).len()).collect();
        let mut dashed = false;
        for (i, sentence) in list.iter().enumerate() {
            if counts[i] > LINT_LIMITS.sentence_words {
                self.add(
                    place,
                    LintRule::LongSentence,
                    excerpt(&unmask(sentence, &masked.spans)),
                    format!("{} words (more than {})", counts[i], LINT_LIMITS.sentence_words),
                    if opts.sentence_room.is_some_and(|room| room <= 0) {
                        format!(
                            "shorten it (drop a detail, the steps can carry it) rather than split it: this field already has the most sentences tour-summary allows ({})",
                            list.len()
                        )
                    } else {
                        "split it: one fact per sentence, aim for 15-20 words".to_string()
                    },
                );
            }
            let mut subject = bare_subject(sentence);
            if subject.as_deref() == Some("It")
                && i > 0
                && opts.summary
                && bare_subject(&list[0]).is_none()
            {
                subject = None; // the first sentence names the thing (or starts with a verb next to its label)
            }
            // a box or concept named so ("Rate limiting") is the subject the text should have
            let found = if subject.is_none() {
                abstract_subject(sentence)
            } else {
                None
            };
            let action = found.filter(|found| !self.names_label(found));
            if let Some(action) = action {
                self.add(
                    place,
                    LintRule::AbstractSubject,
                    excerpt(&unmask(sentence, &masked.spans)),
                    format!("\"{action}\" names an action, not the code that does it"),
                    format!(
                        "make the code the subject (\"`assembleSymbols` assigns ids\", not \"Symbol assembly assigns ids\"){}",
                        if opts.summary {
                            ", or start a box summary with the verb (\"Assigns ids ...\")"
                        } else {
                            ""
                        }
                    ),
                );
            }
            let dashes = DASH.find_iter(&without_code(sentence)).count();
            if dashes >= 2 && !dashed {
                dashed = true;
                self.add(
                    place,
                    LintRule::DashChain,
                    excerpt(&unmask(sentence, &masked.spans)),
                    format!("{dashes} dashes in one sentence"),
                    "split it into sentences, or use commas: one fact per sentence",
                );
            }
            match &subject {
                Some(subject) if subject.starts_with("There ") => self.add(
                    place,
                    LintRule::BareIt,
                    excerpt(&unmask(sentence, &masked.spans)),
                    format!("starts with an empty \"{subject}\""),
                    "make the thing the subject: \"Each worker has one queue\", not \"There is one queue per worker\"",
                ),
                Some(subject) => self.add(
                    place,
                    LintRule::BareIt,
                    excerpt(&unmask(sentence, &masked.spans)),
                    format!("starts with a bare \"{subject}\""),
                    format!(
                        "name the subject (\"The router ...\", \"ServerErrorMiddleware ...\"): a reader who jumps here does not know what \"{subject}\" is"
                    ),
                ),
                None => {}
            }
        }
        let passive: Vec<String> = list
            .iter()
            .flat_map(|sentence| passives(sentence))
            .collect();
        let first_passive = if opts.summary && !list.is_empty() {
            passives(main_clause(&list[0]))
        } else {
            Vec::new()
        };
        let passive_hint = "name who does it: \"The CLI writes the accepted changes\", not \"Accepted changes are written\"; \
                            for a state, use a plain verb (\"is on\", \"runs only on Linux\")";
        if passive.len() < LINT_LIMITS.passive_clauses && !first_passive.is_empty() {
            self.add(
                place,
                LintRule::PassiveVoice,
                excerpt(&unmask(&list[0], &masked.spans)),
                format!(
                    "a passive clause (\"{}\") in the first sentence of a summary: who does it?",
                    first_passive[0]
                ),
                passive_hint,
            );
        } else if passive.len() >= LINT_LIMITS.passive_clauses {
            let shown: Vec<&String> = passive
                .iter()
                .collect::<IndexSet<_>>()
                .into_iter()
                .take(3)
                .collect();
            let with_passive = list
                .iter()
                .find(|sentence| !passives(sentence).is_empty())
                .map_or("", String::as_str);
            self.add(
                place,
                LintRule::PassiveVoice,
                excerpt(&unmask(with_passive, &masked.spans)),
                format!(
                    "{} passive clauses ({}{}): who does it?",
                    passive.len(),
                    quoted_list(shown.iter().map(|p| p.as_str())),
                    if passive.len() > 3 { ", ..." } else { "" }
                ),
                passive_hint,
            );
        }
        let counted: Vec<usize> = counts.iter().copied().filter(|&n| n > 0).collect();
        if counted.len() >= 2 {
            let average = counted.iter().sum::<usize>() as f64 / counted.len() as f64;
            if average > LINT_LIMITS.average_words as f64 {
                self.add(
                    place,
                    LintRule::LongAverage,
                    excerpt(&unmask(&list[0], &masked.spans)),
                    format!(
                        "{} sentences, {} words on average (more than {})",
                        counted.len(),
                        to_fixed_1(average),
                        LINT_LIMITS.average_words
                    ),
                    "shorten the sentences: one fact each, aim for 15-20 words",
                );
            }
        }
        self.words(place, &masked, &opts.evidence);
        Some(masked)
    }
}

/// `items.map((w) => `"${w}"`).join(", ")`.
fn quoted_list<'a>(items: impl IntoIterator<Item = &'a str>) -> String {
    items
        .into_iter()
        .map(|w| format!("\"{w}\""))
        .collect::<Vec<_>>()
        .join(", ")
}

// ─── Reading the explainer ──────────────────────────────────────────────────────────────────────

static EMPTY_RECORD: LazyLock<JsonMap> = LazyLock::new(JsonMap::new);

/// `record(value)`: the object a value is, or an empty one.
fn record(value: Option<&Value>) -> &JsonMap {
    value.and_then(Value::as_object).unwrap_or(&EMPTY_RECORD)
}

/// `list(explainer[key])`.
fn list_of<'a>(explainer: &'a Explainer, key: &str) -> &'a [Value] {
    arr(explainer.get(key))
}

/// `str(item[key])`.
fn str_of<'a>(item: &'a JsonMap, key: &str) -> Option<&'a str> {
    item.get(key).and_then(Value::as_str)
}

/// Stored summaries by element id: nodes, edges, concepts and sequence/flow steps.
fn stored_summaries(explainer: &Explainer) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let mut take = |item: &Value| {
        let item = record(Some(item));
        if let (Some(id), Some(summary)) = (str_of(item, "id"), str_of(item, "summary")) {
            if !js_trim(summary).is_empty() {
                out.insert(id.to_string(), summary.to_string());
            }
        }
    };
    for node in list_of(explainer, "nodes") {
        take(node);
    }
    for edge in list_of(explainer, "edges") {
        take(edge);
    }
    for concept in list_of(explainer, "concepts") {
        take(concept);
    }
    for view in list_of(explainer, "views") {
        for step in arr(record(Some(view)).get("steps")) {
            take(step);
        }
    }
    out
}

// ─── Order checks ───────────────────────────────────────────────────────────────────────────────

/// What the order checks need to know about the explainer, by id (the first entry of an id wins).
struct Lookup<'a> {
    nodes: IndexMap<&'a str, &'a JsonMap>,
    views: IndexMap<&'a str, &'a JsonMap>,
    /// Flow and sequence steps.
    steps: IndexMap<&'a str, &'a JsonMap>,
    edges: IndexMap<&'a str, &'a JsonMap>,
    concepts: IndexMap<&'a str, &'a JsonMap>,
    /// The views as stored, for `derive_graph` (Rust only).
    view_values: IndexMap<&'a str, &'a Value>,
}

fn lookup(explainer: &Explainer) -> Lookup<'_> {
    fn by_id<'a>(items: &'a [Value], into: &mut IndexMap<&'a str, &'a JsonMap>) {
        for value in items {
            let item = record(Some(value));
            if let Some(id) = str_of(item, "id") {
                into.entry(id).or_insert(item);
            }
        }
    }
    let mut steps = IndexMap::new();
    for view in list_of(explainer, "views") {
        by_id(arr(record(Some(view)).get("steps")), &mut steps);
    }
    let mut nodes = IndexMap::new();
    by_id(list_of(explainer, "nodes"), &mut nodes);
    let mut views = IndexMap::new();
    by_id(list_of(explainer, "views"), &mut views);
    let mut edges = IndexMap::new();
    by_id(list_of(explainer, "edges"), &mut edges);
    let mut concepts = IndexMap::new();
    by_id(list_of(explainer, "concepts"), &mut concepts);
    let mut view_values = IndexMap::new();
    for value in list_of(explainer, "views") {
        if let Some(id) = str_of(record(Some(value)), "id") {
            view_values.entry(id).or_insert(value);
        }
    }
    Lookup {
        nodes,
        views,
        steps,
        edges,
        concepts,
        view_values,
    }
}

/// The strings of a list field of an entry.
fn strings(item: Option<&&JsonMap>, key: &str) -> Vec<String> {
    arr(item.and_then(|item| item.get(key)))
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

/// The members of a group, as stored.
fn members_of(id: &str, at: &Lookup<'_>) -> Vec<String> {
    strings(at.nodes.get(id), "members")
}

/// Is `inner` the same as `outer` or inside it? A symbol is inside its file, its directories and its parent symbols;
/// a file inside its directories; anything inside the repo; a member (and what is inside it) inside its group.
fn within(inner: &str, outer: &str, at: &Lookup<'_>, seen: &mut HashSet<String>) -> bool {
    if inner == outer {
        return true;
    }
    let o = parse_id(outer);
    match o {
        ParsedId::Repo => return true,
        ParsedId::Group { .. } => {
            if !seen.insert(outer.to_string()) {
                return false;
            }
            return members_of(outer, at)
                .iter()
                .any(|member| within(inner, member, at, seen));
        }
        _ => {}
    }
    let i = parse_id(inner);
    let inner_path = match &i {
        ParsedId::Symbol { file, .. } => *file,
        ParsedId::File { path } | ParsedId::Dir { path } => *path,
        _ => "",
    };
    if inner_path.is_empty() {
        return false;
    }
    match o {
        ParsedId::Dir { path } => inner_path.starts_with(&format!("{path}/")),
        ParsedId::File { path } => matches!(i, ParsedId::Symbol { file, .. } if file == path),
        ParsedId::Symbol {
            file: outer_file,
            path: outer_path,
            ..
        } => matches!(
            i,
            ParsedId::Symbol { file, path, .. } if file == outer_file && path.starts_with(&format!("{outer_path}."))
        ),
        _ => false,
    }
}

/// `within` with a fresh `seen`.
fn inside(inner: &str, outer: &str, at: &Lookup<'_>) -> bool {
    within(inner, outer, at, &mut HashSet::new())
}

/// The boxes a tour step shows: its focus, the ends of a focused step or edge, the related ids of a concept.
fn shown_by(focus: &str, at: &Lookup<'_>) -> Vec<String> {
    let mut out = vec![focus.to_string()];
    if let Some(step) = at.steps.get(focus).or_else(|| at.edges.get(focus)) {
        for key in ["from", "to"] {
            if let Some(end) = str_of(step, key) {
                out.push(end.to_string());
            }
        }
    }
    if let ParsedId::DerivedEdge { from, to, .. } = parse_id(focus) {
        out.push(from.to_string());
        out.push(to.to_string());
    }
    out.extend(strings(at.concepts.get(focus), "related"));
    out
}

/// The names a note may use for a box: its label, and for code its symbol path or file name.
fn names_of(id: &str, at: &Lookup<'_>) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    if let Some(label) = at.nodes.get(id).and_then(|node| str_of(node, "label")) {
        if !js_trim(label).is_empty() {
            names.push(js_trim(label).to_string());
        }
    }
    match parse_id(id) {
        ParsedId::Symbol { path, .. } => {
            let last: Vec<&str> = path.split('.').collect();
            names.push(path.to_string());
            names.push(last[last.len().saturating_sub(2)..].join("."));
            // the method name alone ("findEdge" for nodes.findEdge), when it is long enough not to be a common word;
            // a short one ("Pop") only in backticks
            if last.len() > 1 {
                let name = last[last.len() - 1];
                names.push(if utf16_len(name) >= 4 {
                    name.to_string()
                } else {
                    format!("`{name}`")
                });
            }
        }
        parsed @ (ParsedId::File { path } | ParsedId::Dir { path }) => {
            let base = path.rfind('/').map_or(path, |slash| &path[slash + 1..]);
            names.push(base.to_string());
            // `base.replace(/\.[^.]+$/, "")`
            let bare = match base.rfind('.') {
                Some(dot) if dot + 1 < base.len() => &base[..dot],
                _ => base,
            };
            if matches!(parsed, ParsedId::File { .. }) && utf16_len(bare) >= 4 {
                names.push(bare.to_string());
            }
        }
        _ => {}
    }
    let unique: IndexSet<String> = names.into_iter().collect();
    unique.into_iter().filter(|name| !name.is_empty()).collect()
}

/// The label a person sees for a box: its stored label, else the symbol path or file name from the id.
fn label_of(id: &str, at: &Lookup<'_>) -> String {
    names_of(id, at)
        .into_iter()
        .next()
        .unwrap_or_else(|| id.to_string())
}

/// Is this a test: an id in a test file (`is_test_file`), or a group whose members are all tests?
fn is_test(id: &str, at: &Lookup<'_>, seen: &mut HashSet<String>) -> bool {
    match parse_id(id) {
        ParsedId::Symbol { file, .. } => is_test_file(file),
        ParsedId::File { path } => is_test_file(path),
        ParsedId::Dir { path } => is_test_file(&format!("{path}/x")),
        ParsedId::Group { .. } if !seen.contains(id) => {
            seen.insert(id.to_string());
            let members = members_of(id, at);
            !members.is_empty() && members.iter().all(|member| is_test(member, at, seen))
        }
        _ => false,
    }
}

/// `view.type === "graph"`.
fn is_graph(view: &JsonMap) -> bool {
    str_of(view, "type") == Some("graph")
}

/// Does concept `id` light up a box or lifeline of `view` (one of its `related` ids is in the picture)?
fn lights_up(id: &str, view: Option<&JsonMap>, at: &Lookup<'_>) -> bool {
    let Some(view) = view else {
        return false;
    };
    let shown = strings(
        Some(&view),
        if is_graph(view) {
            "include"
        } else {
            "participants"
        },
    );
    strings(at.concepts.get(id), "related")
        .iter()
        .any(|related| {
            shown
                .iter()
                .any(|shown| inside(related, shown, at) || inside(shown, related, at))
        })
}

/// Words of a step title that mark what belongs at the end of a tour.
static LATE_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    js_re(r"(?i-u:\b(?:edge|corner)[ -]cases?\b|\bgotchas?\b|\bopen questions?\b)")
});

/// A graph view with at least one box that has a `role`: a system map, or the inside of one service.
fn is_architecture_view(view: Option<&JsonMap>, at: &Lookup<'_>) -> bool {
    let Some(view) = view else {
        return false;
    };
    if !is_graph(view) {
        return false;
    }
    arr(view.get("include")).iter().any(|id| {
        id.as_str()
            .and_then(|id| at.nodes.get(id))
            .is_some_and(|node| node.get("role").is_some_and(Value::is_string))
    })
}

/// Is a code span an example value rather than the name of a piece of code? Numbers (`503`, `-1`, `1.5`, `0x1f`,
/// `10_000`, `30s`, `5%`), `null`, `true`, `Infinity` and the like, quoted strings (`"utf-8"`, `'a'`), and URLs or
/// route paths (`/admin/*`, `users/{id}`, `lots/of/:fun`). The skill asks for concrete inputs (writing.md section
/// 4, explain-change.md section 4), so they do not count as code names.
pub fn is_literal(span: &str) -> bool {
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
        js_re(
            r"^(?i-u:[-+]?(?:0[xob][0-9a-f_]+|[0-9][0-9_,]*(?:\.[0-9]+)?(?:e[-+]?[0-9]+)?)(?:[a-z]{1,3}|%)?)$",
        )
    });
    static URL: LazyLock<Regex> = LazyLock::new(|| js_re(r"^(?i-u:[a-z][a-z+.-]*)://"));
    static NOT_PATH: LazyLock<Regex> = LazyLock::new(|| js_re(r"[\s(]"));
    static PATH: LazyLock<Regex> =
        LazyLock::new(|| js_re(r"^/|\{[^}]*\}|(?:^|/):[A-Za-z0-9_]+|(?:^|/)\*+(?:$|/)"));
    // `span.replace(/^`+|`+$/g, "")`
    let text = js_trim(span.trim_start_matches('`').trim_end_matches('`'));
    // (LITERAL_WORDS: the code literals, and `Infinity`, `-Infinity`, `NULL`, `nullptr`)
    if text.is_empty()
        || CODE_LITERALS.contains(&text)
        || ["Infinity", "-Infinity", "NULL", "nullptr"].contains(&text)
    {
        return true;
    }
    // a number, with a sign, a fraction, digit groups, an exponent, a base prefix or a short unit (10ms, 2x, 5%)
    if NUMBER.is_match(text) {
        return true;
    }
    // a quoted string: `/^(["'])[^"'\n]*\1$/`
    if let Some(quote) = text.chars().next().filter(|c| *c == '"' || *c == '\'') {
        let inner = &text[1..];
        if inner.ends_with(quote) && !inner[..inner.len() - 1].contains(['"', '\'', '\n']) {
            return true;
        }
    }
    if URL.is_match(text) {
        return true; // a URL
    }
    // a path or a route: one word that starts with `/`, or has a `{param}`, a `:param` or a `*` segment
    if !NOT_PATH.is_match(text) && PATH.is_match(text) {
        return true;
    }
    !text.chars().any(|c| is_letter(c) || is_number(c)) // punctuation alone (`-`, `/`, `*`)
}

/// A sentence that says which files a map leaves off ("Two helper files, `is.ts` and `types.ts`, are left off").
static LEFT_OFF: LazyLock<Regex> = LazyLock::new(|| {
    js_re(
        r"\b(?i-u:left (?:off|out)|leaves? (?:off|out)|off (?:the|this) map|not on (?:the|this) map)\b",
    )
});

/// A code span that names a file (`is.ts`, `src/types.ts`): one word with an extension.
static FILE_NAME: LazyLock<Regex> =
    LazyLock::new(|| js_re(r"^`+[A-Za-z0-9_./-]+\.[A-Za-z][A-Za-z0-9_]{0,5}`+$"));

/// The code names of a masked text that `code-heavy` counts: its different code spans, without example values
/// (`is_literal`) and without the file names in a sentence that lists what a map leaves off (the skill asks for
/// that list). `Err` is the `TypeError` of the TypeScript, for a placeholder of a span that is not there.
fn counted_code_names(masked: &Masked) -> Result<Vec<String>, Error> {
    let mut exempt: HashSet<usize> = HashSet::new();
    for sentence in sentences(&masked.text) {
        if !LEFT_OFF.is_match(&without_code(&sentence)) {
            continue;
        }
        for m in PLACEHOLDER_RE.captures_iter(&sentence) {
            let index = m[1].parse::<usize>().ok();
            let Some(span) = index.and_then(|index| masked.spans.get(index)) else {
                return Err(Error::new(
                    "Cannot read properties of undefined (reading 'trim')",
                ));
            };
            if FILE_NAME.is_match(js_trim(span)) {
                exempt.extend(index);
            }
        }
    }
    let names: IndexSet<String> = masked
        .spans
        .iter()
        .enumerate()
        .filter(|(i, span)| !exempt.contains(i) && !is_literal(span))
        .map(|(_, span)| js_trim(span).to_string())
        .collect();
    Ok(names.into_iter().collect())
}

/// `code-heavy`: a text that names more different pieces of code (code spans) than `limit`. A reader who does not
/// know the code learns the idea from plain words; the code is one click away. Example values do not count.
fn code_heavy(
    lint: &mut Linter,
    place: &Where,
    text: &str,
    masked: &Masked,
    limit: usize,
    what: &str,
) -> Result<(), Error> {
    // a draft's placeholder lists names as hints for the writer: judge the text once it is written
    if has_todo(text) {
        return Ok(());
    }
    let names = counted_code_names(masked)?;
    if names.len() <= limit {
        return Ok(());
    }
    lint.add(
        place,
        LintRule::CodeHeavy,
        excerpt(js_trim(text)),
        format!(
            "{} code names ({}{}); {what} takes at most {limit}",
            names.len(),
            names.iter().take(4).cloned().collect::<Vec<_>>().join(", "),
            if names.len() > 4 { ", ..." } else { "" }
        ),
        "say what happens in everyday words first (what the part is for, what it keeps or decides); name only the one piece of code the reader should open. \
         Example values (`503`, `-1`, `/admin/*`) do not count; a box you name for tour-covers-map counts when you name it by its label in plain words, without backticks",
    );
    Ok(())
}

/// The title of a note: its `### heading` line, else its first line.
fn note_title(note: Option<&Value>) -> String {
    let Some(note) = note.and_then(Value::as_str) else {
        return String::new();
    };
    let line = note
        .split('\n')
        .find(|l| !js_trim(l).is_empty())
        .unwrap_or("");
    let title = HEADING
        .captures(line)
        .and_then(|c| c.get(1))
        .map_or(line, |m| m.as_str());
    js_trim(title).to_string()
}

/// The first sentence of a note's body (after its `###` title).
fn first_sentence(note: Option<&Value>) -> String {
    static TITLE_LINE: LazyLock<Regex> = LazyLock::new(|| js_re(r"^\s*###[^\n]*\n"));
    static FIRST: LazyLock<Regex> = LazyLock::new(|| js_re(r"^[^\n]*?[.!?](?:\s|$)|^[^\n]*"));
    let Some(note) = note.and_then(Value::as_str) else {
        return String::new();
    };
    let body = TITLE_LINE.replace(note, "");
    let body = js_trim(&body);
    FIRST.find(body).map_or("", |m| m.as_str()).to_string()
}

/// Words of a last step that points on: where next, what to read next, what the tour left out. "Next" alone counts in
/// the title only ("Read next"); in the first sentence it must point on ("read ... next"), not order ("the next job").
/// The last alternative of the TypeScript, `(?:read|open|see|look at|try)\b[^.]{0,40}\bnext\b`, counts up to 40
/// UTF-16 units: `reads_on_next` checks it by hand.
fn where_next(text: &str) -> bool {
    static FIXED: LazyLock<Regex> = LazyLock::new(|| {
        js_re(
            r"\b(?i-u:further|see also|other guides?|where to go|what to read|read on|read more|more to read|beyond (?:this|the) (?:tour|guide)|not on (?:this|the) tour|elsewhere|left out|not cover(?:s|ed)?|did not (?:open|show|cover))\b",
        )
    });
    FIXED.is_match(text) || reads_on_next(text)
}

/// `\b(?:read|open|see|look at|try)\b[^.]{0,40}\bnext\b`, case-insensitive (ASCII).
fn reads_on_next(text: &str) -> bool {
    static VERB: LazyLock<Regex> = LazyLock::new(|| js_re(r"\b(?i-u:read|open|see|look at|try)\b"));
    let ascii_word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
    VERB.find_iter(text).any(|verb| {
        let mut units = 0;
        let mut at = verb.end();
        loop {
            let rest = &text[at..];
            if rest.len() >= 4
                && rest.as_bytes()[..4].eq_ignore_ascii_case(b"next")
                && !ascii_word(char_before(text, at))
                && !ascii_word(char_at(text, at + 4))
            {
                return true;
            }
            let Some(c) = rest.chars().next() else {
                return false;
            };
            units += c.len_utf16();
            if c == '.' || units > 40 {
                return false;
            }
            at += c.len_utf8();
        }
    })
}

/// `\bnext\b`, case-insensitive (ASCII).
static NEXT_WORD: LazyLock<Regex> = LazyLock::new(|| js_re(r"\b(?i-u:next)\b"));

/// The strings of a list.
fn string_items(value: Option<&Value>) -> Vec<&str> {
    arr(value).iter().filter_map(Value::as_str).collect()
}

/// `tour-first-step`, `tour-length`, `tour-ends` and `tour-covers-map` for one tour (see `LINT_RULES`).
fn order_checks(lint: &mut Linter, tour_id: &str, tour: &JsonMap, at: &Lookup<'_>, change: bool) {
    let place = Where::new(tour_id, LintElementKind::Tour, "steps");
    let steps: Vec<&JsonMap> = arr(tour.get("steps"))
        .iter()
        .map(|step| record(Some(step)))
        .collect();
    let focus_of = |step: &JsonMap| -> Vec<String> {
        string_items(step.get("focus"))
            .into_iter()
            .map(str::to_string)
            .collect()
    };
    let view_of = |step: &JsonMap| -> Option<&JsonMap> {
        at.views.get(str_of(step, "view").unwrap_or("")).copied()
    };
    // `String(view.type)` and `str(view.id)` in a template
    let type_of = |view: &JsonMap| js_string(view.get("type"));
    let id_of = |view: &JsonMap| str_of(view, "id").unwrap_or("undefined").to_string();

    let uses_map = steps.iter().any(|step| view_of(step).is_some_and(is_graph));
    // the first step shows the big picture
    if let Some(first) = steps.first() {
        let mut reasons: Vec<String> = Vec::new();
        let focus = focus_of(first);
        let main: Vec<&String> = focus
            .iter()
            .filter(|id| !matches!(parse_id(id), ParsedId::Concept { .. }))
            .collect();
        if !main.is_empty() && main.iter().all(|id| is_test(id, at, &mut HashSet::new())) {
            reasons.push("it focuses a test".to_string());
        }
        let title = note_title(first.get("note"));
        if let Some(late) = LATE_WORDS.find(&title) {
            reasons.push(format!("its title says \"{}\"", late.as_str()));
        }
        let view = view_of(first);
        if let Some(view) = view {
            if !is_graph(view) && uses_map {
                reasons.push(format!(
                    "it opens on the {} {}, not on the map",
                    type_of(view),
                    id_of(view)
                ));
            }
        }
        // a concept alone is fine when the picture lights up the boxes it relates to (the key idea, on the map)
        if !focus.is_empty() && main.is_empty() && !focus.iter().any(|id| lights_up(id, view, at)) {
            reasons.push(
                "it focuses only a concept, and nothing in its picture lights up".to_string(),
            );
        }
        if !reasons.is_empty() {
            let quote = if title.is_empty() {
                focus.join(", ")
            } else {
                title
            };
            lint.add(
                &place,
                LintRule::TourFirstStep,
                excerpt(&quote),
                format!(
                    "the first step ({}) does not show the big picture: {}",
                    str_of(first, "id").unwrap_or("?"),
                    reasons.join("; ")
                ),
                "start with the big picture: a step on the map that focuses the main box and says what the whole thing does; \
                 tests, edge cases and open questions come last",
            );
        }
    }

    // the last step goes back to the map and says where next; a talk and a change end on their own point (the risk)
    if let Some(last) = steps.last() {
        if steps.len() >= LINT_LIMITS.tour_ends_steps && uses_map && !change && !is_talk(tour) {
            let view = view_of(last);
            let on_map = view.is_some_and(is_graph);
            // its title or first sentence says so: "Where to go next", "Read next: ...", "What this tour left out"
            let title = note_title(last.get("note"));
            let start = format!("{title} {}", first_sentence(last.get("note")));
            if !on_map || !(where_next(&start) || NEXT_WORD.is_match(&title)) {
                let last_id = str_of(last, "id");
                lint.add(
                    &place,
                    LintRule::TourEnds,
                    excerpt(if title.is_empty() { last_id.unwrap_or("") } else { &title }),
                    if on_map {
                        format!(
                            "the last step ({}) is on the map, but its title and first sentence do not say where to go next",
                            last_id.unwrap_or("?")
                        )
                    } else {
                        format!(
                            "the last step ({}) is {}, not on the map",
                            last_id.unwrap_or("?"),
                            match view {
                                Some(view) => format!("on the {} {}", type_of(view), id_of(view)),
                                None => "on no diagram".to_string(),
                            }
                        )
                    },
                    "end on the map with where next: title the last step \"Where to go next\" (or start it with \"Read next:\"), and name the boxes the tour did not open or the next guide to read",
                );
            }
        }
    }

    // a tour that follows a path answers one question: one map and one flow or sequence (SKILL.md's budget table). A
    // change, a talk and an architecture tour have budgets of their own.
    let mut by_view: IndexMap<String, &JsonMap> = IndexMap::new();
    for step in &steps {
        if let Some(view) = view_of(step) {
            by_view.insert(str_of(view, "id").unwrap_or("").to_string(), view);
        }
    }
    let views: Vec<&JsonMap> = by_view.into_values().collect();
    let type_is =
        |view: &JsonMap, kinds: &[&str]| str_of(view, "type").is_some_and(|t| kinds.contains(&t));
    let paths: Vec<&JsonMap> = views
        .iter()
        .copied()
        .filter(|view| type_is(view, &["sequence", "flow"]))
        .collect();
    let graphs: Vec<&JsonMap> = views
        .iter()
        .copied()
        .filter(|view| is_graph(view))
        .collect();
    if !paths.is_empty()
        && !change
        && !is_talk(tour)
        && !graphs
            .iter()
            .any(|view| is_architecture_view(Some(view), at))
        && (paths.len() > LINT_LIMITS.tour_paths || graphs.len() > LINT_LIMITS.tour_maps)
    {
        lint.add(
            &place,
            LintRule::ManyDiagrams,
            excerpt(
                &views
                    .iter()
                    .map(|view| str_of(view, "id").unwrap_or("?"))
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            format!(
                "{} ({}, {}): a tour that follows a path uses at most {} map and {} flow or sequence",
                plural(views.len(), "diagram", None),
                plural(graphs.len(), "map", None),
                plural(paths.len(), "flow or sequence", Some("flows or sequences")),
                LINT_LIMITS.tour_maps,
                LINT_LIMITS.tour_paths
            ),
            "keep the diagram that answers the question and show the rest in its steps' code, or split the tour in two (one per question)",
        );
    }

    if steps.len() > LINT_LIMITS.tour_steps {
        lint.add(
            &place,
            LintRule::TourLength,
            excerpt(str_of(tour, "title").unwrap_or(tour_id)),
            format!("{} steps (more than {})", steps.len(), LINT_LIMITS.tour_steps),
            "split the tour (one tour per part or question), or merge steps that make the same point",
        );
    }

    // a small map: every box is visited by a step, or at least named in the text
    let shown: Vec<String> = steps
        .iter()
        .flat_map(|step| focus_of(step))
        .flat_map(|id| shown_by(&id, at))
        .collect();
    let text = std::iter::once(str_of(tour, "summary").unwrap_or(""))
        .chain(steps.iter().map(|step| str_of(step, "note").unwrap_or("")))
        .collect::<Vec<_>>()
        .join("\n")
        .replace('`', "");
    let view_ids: IndexSet<Option<&str>> = steps.iter().map(|step| str_of(step, "view")).collect();
    let maps: Vec<&JsonMap> = view_ids
        .into_iter()
        .filter_map(|id| at.views.get(id.unwrap_or("")).copied())
        .filter(|view| is_graph(view))
        .collect();
    for view in maps {
        let boxes = string_items(view.get("include"));
        if boxes.is_empty() || boxes.len() > LINT_LIMITS.map_boxes {
            continue;
        }
        let missed: Vec<String> = boxes
            .iter()
            .filter(|r#box| {
                !shown
                    .iter()
                    .any(|id| inside(id, r#box, at) || inside(r#box, id, at))
                    && !names_of(r#box, at).iter().any(|name| names(&text, name))
            })
            .map(|r#box| r#box.to_string())
            .collect();
        if missed.is_empty() {
            continue;
        }
        let labels: Vec<String> = missed.iter().map(|r#box| label_of(r#box, at)).collect();
        let one = missed.len() == 1;
        let view_id = str_of(view, "id");
        lint.findings.push(LintFinding {
            rule: LintRule::TourCoversMap,
            severity: None,
            element_id: place.element_id.clone(),
            kind: place.kind,
            view: view_id.map(str::to_string),
            field: place.field.clone(),
            quote: excerpt(&labels.join(", ")),
            message: format!(
                "{} of the map {} ({} boxes) never {} up: no step focuses {}, no note names {}",
                plural(missed.len(), "box", Some("boxes")),
                view_id.unwrap_or("undefined"),
                boxes.len(),
                if one { "comes" } else { "come" },
                if one { "it" } else { "them" },
                if one { "it" } else { "them" }
            ),
            hint: "give each box a step, name it in a note and say why the tour skips it, or take it off the map. A plain-word name counts (\"web server\" for \"Web servers\")".to_string(),
            ids: Some(missed),
            view_after_field: true,
        });
    }
}

// ─── Reader checks: what the viewer will show ───────────────────────────────────────────────────

/// Does this element (or flow / sequence step) carry anchors of its own? An edge with `via` counts: the index
/// references of its hops are its code (validate checks that each hop has them, or anchors).
fn has_anchors(item: &JsonMap) -> bool {
    !arr(item.get("anchors")).is_empty() || !arr(item.get("via")).is_empty()
}

/// Any element by id: a node, an edge, a concept or a flow / sequence step.
fn element_of<'a>(id: &str, at: &Lookup<'a>) -> Option<&'a JsonMap> {
    at.nodes
        .get(id)
        .or_else(|| at.edges.get(id))
        .or_else(|| at.concepts.get(id))
        .or_else(|| at.steps.get(id))
        .copied()
}

/// The names of what a tour step shows with its code (`Evidence.names`): every element it focuses when the step has
/// `code` ranges, else the focused elements with anchors and the focused code (symbols, files). Their labels, and
/// for code the symbol path or file name.
fn evidence_names(step: &JsonMap, at: &Lookup<'_>) -> Vec<String> {
    let code = !arr(step.get("code")).is_empty();
    let mut out: IndexSet<String> = IndexSet::new();
    for id in string_items(step.get("focus")) {
        let item = element_of(id, at);
        let code_id = matches!(
            parse_id(id),
            ParsedId::Symbol { .. } | ParsedId::File { .. }
        );
        if !code && !item.is_some_and(has_anchors) && !code_id {
            continue;
        }
        out.extend(names_of(id, at));
        if let Some(label) = item.and_then(|item| str_of(item, "label")) {
            if !js_trim(label).is_empty() {
                out.insert(js_trim(label).to_string());
            }
        }
    }
    out.into_iter().collect()
}

/// Is this tour a talk (its id or title says talk, presentation, demo or slides)? Present shows it.
fn is_talk(tour: &JsonMap) -> bool {
    static TALK: LazyLock<Regex> =
        LazyLock::new(|| js_re(r"\b(?i-u:talks?|present(?:ation)?|demo|slides?)\b"));
    let text = format!(
        "{} {}",
        str_of(tour, "id").unwrap_or(""),
        str_of(tour, "title").unwrap_or("")
    )
    .replace([':', '_', '-'], " ");
    TALK.is_match(&text)
}

/// Would the viewer make a title of this note without a heading (`stepTitle.ts` in the viewer)? Its first sentence
/// (not a list, a quote, a table or code) of at most `title_sentence_chars` characters, markdown marks left out.
fn sentence_title(note: &str) -> bool {
    static NOT_TEXT: LazyLock<Regex> =
        LazyLock::new(|| js_re(r"^(?:[-+>|]|\*\s|[0-9]+[.)]\s|```|~~~)"));
    static BLANK_LINE: LazyLock<Regex> = LazyLock::new(|| js_re(r"\n[ \t]*\n"));
    static ABBREVIATION: LazyLock<Regex> =
        LazyLock::new(|| js_re(r"(?:^|[\s(])(?i-u:e\.g|i\.e|etc|vs|cf)$"));
    static LAST_DOT: LazyLock<Regex> = LazyLock::new(|| js_re(r#"\.(["')\]*]*)$"#));
    let text = js_trim_start(note);
    if NOT_TEXT.is_match(text) {
        return false;
    }
    let paragraph = BLANK_LINE.find(text).map_or(text, |m| &text[..m.start()]);
    let bytes = paragraph.as_bytes();
    let mut end = paragraph.len();
    let mut in_code = false;
    // the marks are ASCII, so a byte is a whole character where it matters
    for i in 0..bytes.len() {
        let c = bytes[i];
        if c == b'`' {
            in_code = !in_code;
        }
        if in_code || !matches!(c, b'.' | b'!' | b'?') {
            continue;
        }
        if c == b'.' && ABBREVIATION.is_match(&paragraph[..i]) {
            continue;
        }
        let mut after = i + 1;
        while after < bytes.len() && matches!(bytes[after], b'"' | b'\'' | b')' | b']' | b'*') {
            after += 1;
        }
        if after == bytes.len()
            || char_at(paragraph, after).is_some_and(crate::util::is_js_whitespace)
        {
            end = after;
            break;
        }
    }
    let plain = plain_text(&paragraph[..end]);
    let title = LAST_DOT.replacen(&plain, 1, "$1");
    !title.is_empty() && utf16_len(&title) <= LINT_LIMITS.title_sentence_chars
}

#[derive(Clone, Debug)]
struct LineRange {
    file: String,
    start_line: f64,
    end_line: f64,
}

/// The resolved ranges of anchors (base anchors left out: they show in a pane of their own).
fn anchor_ranges(anchors: Option<&Value>) -> Vec<LineRange> {
    let mut out = Vec::new();
    for value in arr(anchors) {
        if is_base_anchor(value) {
            continue;
        }
        let anchor = record(Some(value));
        let resolved = record(anchor.get("resolved"));
        let range = record(resolved.get("range"));
        if str_of(resolved, "status") == Some("missing") {
            continue;
        }
        let file = str_of(anchor, "file").filter(|file| !file.is_empty());
        let line = |key: &str| range.get(key).and_then(Value::as_f64);
        if let (Some(file), Some(start_line), Some(end_line)) =
            (file, line("startLine"), line("endLine"))
        {
            out.push(LineRange {
                file: file.to_string(),
                start_line,
                end_line,
            });
        }
    }
    out
}

/// `far-ranges`: a tour step whose code (its `code` ranges, else the anchors of what it focuses) makes more than
/// `places_per_file` places in one file, places being ranges more than `far_range_lines` lines apart. Present shows
/// each place of a file in a pane of its own, up to `places_per_file`; the last pane holds the rest, far apart, and
/// opens at the first of them. (Read steps through the places of a pane one by one, any number.)
fn far_ranges(lint: &mut Linter, place: &Where, step: &JsonMap, at: &Lookup<'_>) {
    let mut ranges = anchor_ranges(step.get("code"));
    if ranges.is_empty() {
        ranges = string_items(step.get("focus"))
            .into_iter()
            .flat_map(|id| anchor_ranges(element_of(id, at).and_then(|item| item.get("anchors"))))
            .collect();
    }
    let mut by_file: IndexMap<String, Vec<LineRange>> = IndexMap::new();
    for range in ranges {
        by_file.entry(range.file.clone()).or_default().push(range);
    }
    let n = js_number_to_string;
    let span = |(from, to): &(f64, f64)| format!("{}-{}", n(*from), n(*to));
    for (file, mut in_file) in by_file {
        in_file.sort_by(|a, b| {
            a.start_line
                .partial_cmp(&b.start_line)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let mut places: Vec<(f64, f64)> = Vec::new();
        for range in &in_file {
            match places.last_mut() {
                Some(last) if range.start_line - last.1 <= LINT_LIMITS.far_range_lines => {
                    last.1 = last.1.max(range.end_line);
                }
                _ => places.push((range.start_line, range.end_line)),
            }
        }
        if places.len() > LINT_LIMITS.places_per_file {
            let rest = &places[LINT_LIMITS.places_per_file - 1..];
            lint.add(
                &place.field("code"),
                LintRule::FarRanges,
                format!("{file}:{}", places.iter().map(span).collect::<Vec<_>>().join(", ")),
                format!(
                    "the ranges in {file} are {} places over {} lines apart: a slide shows {} panes of one file, so its last pane holds {}, {} lines apart, and opens at the first",
                    places.len(),
                    n(LINT_LIMITS.far_range_lines),
                    LINT_LIMITS.places_per_file,
                    rest.iter().map(span).collect::<Vec<_>>().join(" and "),
                    n(rest[1].0 - rest[0].1)
                ),
                format!(
                    "keep the places the note is about (at most {} in one file), or split the step in two; ranges close together are one place",
                    LINT_LIMITS.places_per_file
                ),
            );
            return;
        }
    }
}

/// `many-ranges`: a tour step with no `code` shows the code of what it focuses. A box with no anchors of its own
/// falls back to its code (`code_focus`: a folder's files, a group's members). More ranges than a step holds are a
/// list to scroll, not the code the note is about. Anchors an author wrote on the focus are judged as written.
fn many_ranges(
    lint: &mut Linter,
    place: &Where,
    step: &JsonMap,
    at: &Lookup<'_>,
    model: &ExplainerModel<'_>,
) -> Result<(), Error> {
    if !arr(step.get("code")).is_empty() {
        return Ok(());
    }
    let focus: Vec<&str> = string_items(step.get("focus"))
        .into_iter()
        .filter(|id| arr(element_of(id, at).and_then(|item| item.get("anchors"))).is_empty())
        .collect();
    let ranges = code_focus(&focus, model, &FocusOptions::default())?;
    if ranges.len() <= LINT_LIMITS.step_ranges {
        return Ok(());
    }
    let files: IndexSet<&str> = ranges.iter().map(|r| r.file.as_str()).collect();
    lint.add(
        &place.field("code"),
        LintRule::ManyRanges,
        excerpt(&files.iter().copied().collect::<Vec<_>>().join(", ")),
        format!(
            "no `code`, so the step shows the code of its focus: {} in {} (at most {})",
            plural(ranges.len(), "range", None),
            plural(files.len(), "file", None),
            LINT_LIMITS.step_ranges
        ),
        format!(
            "give the step `code` with the {} ranges the note is about, or focus a smaller box",
            LINT_LIMITS.step_ranges
        ),
    );
    Ok(())
}

/// The files a tour step shows code of: its ranges, and what it focuses (a symbol or a file, and the members, ends
/// and anchors of what it focuses); the folders it focuses, which show the files in them as boxes only.
fn files_shown(step: &JsonMap, at: &Lookup<'_>) -> (HashSet<String>, Vec<String>) {
    fn visit(
        id: &str,
        seen: &mut HashSet<String>,
        at: &Lookup<'_>,
        files: &mut HashSet<String>,
        dirs: &mut Vec<String>,
    ) {
        if !seen.insert(id.to_string()) {
            return;
        }
        match parse_id(id) {
            ParsedId::Symbol { file, .. } => {
                files.insert(file.to_string());
            }
            ParsedId::File { path } => {
                files.insert(path.to_string());
            }
            ParsedId::Dir { path } => dirs.push(format!("{path}/")),
            _ => {}
        }
        for anchor in arr(element_of(id, at).and_then(|item| item.get("anchors"))) {
            if let Some(file) = str_of(record(Some(anchor)), "file").filter(|file| !file.is_empty())
            {
                files.insert(file.to_string());
            }
        }
        for member in members_of(id, at) {
            visit(&member, seen, at, files, dirs);
        }
    }
    let mut files: HashSet<String> = HashSet::new();
    let mut dirs: Vec<String> = Vec::new();
    for anchor in arr(step.get("code")) {
        if let Some(file) = str_of(record(Some(anchor)), "file").filter(|file| !file.is_empty()) {
            files.insert(file.to_string());
        }
    }
    for focus in string_items(step.get("focus")) {
        let mut seen = HashSet::new();
        for id in shown_by(focus, at) {
            visit(&id, &mut seen, at, &mut files, &mut dirs);
        }
    }
    (files, dirs)
}

/// Why a changed file needs no code on a step, when it has none: docs (`readme`, `*.md`), a test, a lock file, or
/// a rename with no edits. A note that names it is enough; any other changed file needs a step that shows its code.
fn name_is_enough(file: &JsonMap, path: &str) -> Option<&'static str> {
    static DOC_EXTENSION: LazyLock<Regex> =
        LazyLock::new(|| js_re(r"\.(md|mdx|markdown|rst|txt|adoc)$"));
    static DOC_NAME: LazyLock<Regex> = LazyLock::new(|| {
        js_re(r"^(readme|changelog|changes|license|licence|contributing|authors)\b")
    });
    static LOCK: LazyLock<Regex> = LazyLock::new(|| {
        js_re(r"^(package-lock\.json|npm-shrinkwrap\.json|pnpm-lock\.yaml|go\.sum|{dot}*\.lock)$")
    });
    let base = path
        .rfind('/')
        .map_or(path, |slash| &path[slash + 1..])
        .to_lowercase();
    if DOC_EXTENSION.is_match(&base) || DOC_NAME.is_match(&base) || path.starts_with("docs/") {
        return Some("docs");
    }
    if is_test_file(path) {
        return Some("test");
    }
    if LOCK.is_match(&base) {
        return Some("lock file");
    }
    if str_of(file, "status") == Some("renamed") && arr(file.get("hunks")).is_empty() {
        return Some("rename");
    }
    None
}

/// `change-not-shown`: the changed files of a change explainer that no tour step shows the code of (its ranges, or
/// what it focuses). A reviewer reads the tour, not the file list, and a file named in a note is still unseen. Docs,
/// tests, lock files and renames may instead be named in a tour text (by file name, or by path when two changed
/// files share a name).
fn change_checks(lint: &mut Linter, explainer: &Explainer, at: &Lookup<'_>) {
    let change = record(explainer.get("change"));
    let changed: Vec<(&str, Option<&'static str>)> = arr(change.get("files"))
        .iter()
        .map(|file| record(Some(file)))
        .filter_map(|file| str_of(file, "path").map(|path| (path, name_is_enough(file, path))))
        .collect();
    if changed.is_empty() {
        return;
    }
    let mut files: HashSet<String> = HashSet::new();
    let mut dirs: Vec<String> = Vec::new();
    let mut text: Vec<&str> = Vec::new();
    for tour in list_of(explainer, "tours") {
        let tour = record(Some(tour));
        text.push(str_of(tour, "summary").unwrap_or(""));
        for step in arr(tour.get("steps")) {
            let step = record(Some(step));
            let (shown_files, shown_dirs) = files_shown(step, at);
            files.extend(shown_files);
            dirs.extend(shown_dirs);
            text.push(str_of(step, "note").unwrap_or(""));
        }
    }
    let prose = text.join("\n");
    let base_name = |path: &str| -> String {
        path.rfind('/')
            .map_or(path, |slash| &path[slash + 1..])
            .to_string()
    };
    let named = |path: &str| {
        prose.contains(path)
            || (changed
                .iter()
                .filter(|(other, _)| base_name(other) == base_name(path))
                .count()
                == 1
                && prose.contains(&base_name(path)))
    };
    let mut code: Vec<String> = Vec::new();
    let mut other: Vec<(String, String)> = Vec::new();
    for &(path, nameable) in &changed {
        if files.contains(path) {
            continue;
        }
        match nameable {
            None => code.push(path.to_string()),
            Some(why) => {
                if !named(path) && !dirs.iter().any(|dir| path.starts_with(dir.as_str())) {
                    other.push((format!("{path} ({why})"), path.to_string()));
                }
            }
        }
    }
    let missed: Vec<String> = code
        .iter()
        .cloned()
        .chain(other.iter().map(|(entry, _)| entry.clone()))
        .collect();
    if missed.is_empty() {
        return;
    }
    let mut parts: Vec<String> = Vec::new();
    if !code.is_empty() {
        parts.push(format!(
            "no step shows the code of {} (naming a code file in a note is not enough)",
            code.join(", ")
        ));
    }
    if !other.is_empty() {
        parts.push(format!(
            "no step shows or names {}",
            other
                .iter()
                .map(|(entry, _)| entry.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    lint.findings.push(LintFinding {
        rule: LintRule::ChangeNotShown,
        severity: None,
        element_id: "(explainer)".to_string(),
        kind: LintElementKind::Explainer,
        view: None,
        field: "change".to_string(),
        quote: excerpt(&missed.join(", ")),
        message: format!(
            "{} of {} {} on no tour step: {}",
            plural(missed.len(), "changed file", None),
            changed.len(),
            if missed.len() == 1 { "is" } else { "are" },
            parts.join("; ")
        ),
        hint: "show each code file on a step: a range of it in the step's `code`, or a symbol of it in its focus (a one-line change is a one-line range). Docs, tests, lock files and renames may instead be named in a note that says why the tour skips them".to_string(),
        ids: Some(code.iter().cloned().chain(other.into_iter().map(|(_, path)| path)).collect()),
        view_after_field: false,
    });
}

/// The map checks: `big-map` (a graph view a tour shows with more than `tour_map_boxes` boxes), `many-participants`
/// (a sequence view a tour shows with more than `sequence_participants` participants), `long-flow` (a flow view a
/// tour shows with more than `flow_steps` steps), `crowded-map` (more arrows than `edges_per_box` per box, with the
/// ids of the least used drawn edges to hide), and `system-map-no-edges` (an architecture map with a non-component
/// role, at least two boxes and no visible edges or stubs). The box and arrow counts come from the index when there
/// is one (`model`; the rows of a table are not boxes), else from the view's `include` (and no edge checks).
fn map_checks(
    lint: &mut Linter,
    explainer: &Explainer,
    at: &Lookup<'_>,
    model: Option<&ExplainerModel<'_>>,
) {
    let toured: HashSet<Option<&str>> = list_of(explainer, "tours")
        .iter()
        .flat_map(|tour| arr(record(Some(tour)).get("steps")))
        .map(|step| str_of(record(Some(step)), "view"))
        .collect();
    for view in at.views.values() {
        if str_of(view, "type") != Some("sequence") || !toured.contains(&str_of(view, "id")) {
            continue;
        }
        let count = arr(view.get("participants")).len();
        if count <= LINT_LIMITS.sequence_participants {
            continue;
        }
        let view_id = str_of(view, "id").unwrap_or("(view)");
        lint.add(
            &Where::new(view_id, LintElementKind::View, "participants"),
            LintRule::ManyParticipants,
            excerpt(str_of(view, "title").unwrap_or(view_id)),
            format!(
                "{count} participants (more than {}) on a sequence a tour shows: the lifelines get too narrow to read",
                LINT_LIMITS.sequence_participants
            ),
            "fold a helper that one participant calls into that participant's lifeline, or leave out the calls that do not change the answer (and say so in a note)",
        );
    }
    // a flow of a type's states (`xpl draft states`: a step per state and per move) draws a state machine, not a
    // decision: it is not judged (it needs the index to tell)
    let states_of = |view: &JsonMap| {
        string_items(record(view.get("scope")).get("entryPoints"))
            .into_iter()
            .any(|id| {
                // an entry point is a symbol id (`status.py#JobStatus`) or an element id (`sym:status.py#JobStatus`)
                let symbol_id = match id.starts_with("sym:").then(|| parse_id(id)) {
                    Some(ParsedId::Symbol { symbol_id, .. }) => symbol_id,
                    _ => id,
                };
                model
                    .and_then(|model| model.index.symbol(symbol_id))
                    .is_some_and(|symbol| {
                        ["enum", "class", "type", "interface"].contains(&symbol.kind.as_str())
                    })
            })
    };
    for view in at.views.values() {
        if str_of(view, "type") != Some("flow")
            || !toured.contains(&str_of(view, "id"))
            || states_of(view)
        {
            continue;
        }
        let count = arr(view.get("steps")).len();
        if count <= LINT_LIMITS.flow_steps {
            continue;
        }
        let view_id = str_of(view, "id").unwrap_or("(view)");
        lint.add(
            &Where::new(view_id, LintElementKind::View, "steps"),
            LintRule::LongFlow,
            excerpt(str_of(view, "title").unwrap_or(view_id)),
            format!(
                "{count} steps (more than {}) on a flow a tour shows: the boxes get too small to read",
                LINT_LIMITS.flow_steps
            ),
            "split the decision into two flows (which cases, then what happens in each), or merge steps that make the same point",
        );
    }
    for (key, view) in &at.views {
        if !is_graph(view) {
            continue;
        }
        let view_id = str_of(view, "id").unwrap_or("(view)");
        let place = Where::new(view_id, LintElementKind::View, "include");
        // `deriveGraph` throws for a view it cannot draw: no graph then
        let graph = match (model, at.view_values.get(key)) {
            (Some(model), Some(value)) => {
                derive_graph(value, model, &DeriveOptions::default()).ok()
            }
            _ => None,
        };
        // a table of a data-model view is one box, whatever rows it has
        let boxes = match &graph {
            Some(graph) => graph.nodes.iter().filter(|node| node.row.is_none()).count(),
            None => arr(view.get("include")).len(),
        };
        let title = str_of(view, "title").unwrap_or(view_id);
        if toured.contains(&Some(view_id)) && boxes > LINT_LIMITS.tour_map_boxes {
            lint.add(
                &place,
                LintRule::BigMap,
                excerpt(title),
                format!(
                    "{boxes} boxes (more than {}) on a map a tour shows: a guide picture or a slide of it is too small to read",
                    LINT_LIMITS.tour_map_boxes
                ),
                "show fewer boxes: put boxes that work together in a group, leave helpers off the map (and say so in a note), or open the detail on a map of its own (`opens`)",
            );
        }
        let Some(graph) = graph else {
            continue;
        };
        let most = LINT_LIMITS.edges_per_box * boxes.max(1);
        if graph.edges.len() > most {
            let extra = graph.edges.len() - most;
            let mut hidden: Vec<&DerivedEdge<'_>> =
                graph.edges.iter().filter(|edge| !edge.stored).collect();
            hidden.sort_by(|a, b| a.count.cmp(&b.count).then_with(|| cmp(&a.id, &b.id)));
            let hide: Vec<String> = hidden
                .into_iter()
                .take(extra)
                .map(|edge| edge.id.clone())
                .collect();
            lint.findings.push(LintFinding {
                rule: LintRule::CrowdedMap,
                severity: None,
                element_id: place.element_id.clone(),
                kind: place.kind,
                view: None,
                field: "hidden".to_string(),
                quote: excerpt(title),
                message: format!(
                    "{} arrows on {} (more than {} per box): the arrows cross and hide each other",
                    graph.edges.len(),
                    plural(boxes, "box", Some("boxes")),
                    LINT_LIMITS.edges_per_box
                ),
                hint: if hide.is_empty() {
                    "drop some stored edges, or narrow \"edgeKinds\"".to_string()
                } else {
                    format!(
                        "hide the least used ones: add {} to the view's \"hidden\" (the ids are in --json): {}{}",
                        if hide.len() == 1 { "this id" } else { "these ids" },
                        hide.iter().take(4).cloned().collect::<Vec<_>>().join(", "),
                        if hide.len() > 4 { ", ..." } else { "" }
                    )
                },
                ids: Some(hide),
                view_after_field: false,
            });
        }
        let scope = record(view.get("scope"));
        // a role is any stored value but `undefined` (the graph keeps only the roles it knows: read the stored node)
        let has_role = |id: &str| {
            model
                .and_then(|model| model.node(id))
                .and_then(|node| node.entry())
                .and_then(|entry| entry.get("role"))
                .is_some_and(|role| role.as_str() != Some("component"))
        };
        if str_of(scope, "root") == Some("repo")
            && scope.get("depth").and_then(Value::as_f64) == Some(1.0)
            && graph.nodes.len() >= 2
            && graph.edges.is_empty()
            && graph.stubs.is_empty()
            && graph.nodes.iter().any(|node| has_role(&node.id))
        {
            lint.add(
                &place,
                LintRule::SystemMapNoEdges,
                excerpt(title),
                format!(
                    "system map {title} has {} and no arrows",
                    plural(graph.nodes.len(), "box", Some("boxes"))
                ),
                "check whether the map misses arrows the code shows; add only arrows a code link backs",
            );
        }
    }
}

/// The shape of the explainer as a whole: `unused-view` (a view no tour step shows and no box opens, when there is
/// a tour), `many-concepts` (more than `LINT_LIMITS.concepts`), `duplicate-step` (a note copied into another tour).
fn structure_checks(lint: &mut Linter, explainer: &Explainer) {
    let tours: Vec<&JsonMap> = list_of(explainer, "tours")
        .iter()
        .map(|tour| record(Some(tour)))
        .collect();
    let steps: Vec<(&str, &JsonMap)> = tours
        .iter()
        .flat_map(|tour| {
            let tour_id = str_of(tour, "id").unwrap_or("(tour)");
            arr(tour.get("steps"))
                .iter()
                .map(move |step| (tour_id, record(Some(step))))
        })
        .collect();
    if !tours.is_empty() {
        let mut used: HashSet<&str> = HashSet::new();
        for (_, step) in &steps {
            if let Some(view) = str_of(step, "view") {
                used.insert(view);
            }
        }
        for node in list_of(explainer, "nodes") {
            if let Some(opens) = str_of(record(Some(node)), "opens") {
                used.insert(opens);
            }
        }
        for view in list_of(explainer, "views") {
            let view = record(Some(view));
            let Some(id) = str_of(view, "id") else {
                continue;
            };
            if used.contains(id) {
                continue;
            }
            lint.add(
                &Where::new(id, LintElementKind::View, "tours"),
                LintRule::UnusedView,
                excerpt(str_of(view, "title").unwrap_or(id)),
                "no tour step shows this view and no box opens it".to_string(),
                "show it on a tour step, open it from a box (`opens`), or drop it: a reader reaches a diagram from the tour or from a box",
            );
        }
    }

    let concepts: Vec<&str> = list_of(explainer, "concepts")
        .iter()
        .filter_map(|concept| str_of(record(Some(concept)), "id"))
        .collect();
    if concepts.len() > LINT_LIMITS.concepts {
        let focused: HashSet<&str> = steps
            .iter()
            .flat_map(|(_, step)| string_items(step.get("focus")))
            .collect();
        let unfocused: Vec<String> = concepts
            .iter()
            .filter(|id| !focused.contains(*id))
            .map(|id| id.to_string())
            .collect();
        let quote = if unfocused.is_empty() {
            concepts.join(", ")
        } else {
            unfocused.join(", ")
        };
        lint.findings.push(LintFinding {
            rule: LintRule::ManyConcepts,
            severity: None,
            element_id: "(explainer)".to_string(),
            kind: LintElementKind::Explainer,
            view: None,
            field: "concepts".to_string(),
            quote: excerpt(&quote),
            message: format!(
                "{} concepts (more than {}); {} of them no tour step focuses",
                concepts.len(),
                LINT_LIMITS.concepts,
                unfocused.len()
            ),
            hint: "keep the few ideas a reader needs (the skill asks for 0-3): merge concepts that make the same point, turn a case into a `detail` line, or drop the ones no step uses".to_string(),
            ids: Some(unfocused),
            view_after_field: false,
        });
    }

    // say it once: a note copied from a step of another tour
    struct Seen<'a> {
        id: String,
        tour_id: &'a str,
        words: Vec<String>,
    }
    let mut seen: Vec<Seen<'_>> = Vec::new();
    for &(tour_id, step) in &steps {
        let Some(note) = str_of(step, "note") else {
            continue;
        };
        if has_todo(note) {
            continue;
        }
        let masked = mask(note);
        let words = content_words(&masked.text, &masked.spans);
        let id = format!("{tour_id}/{}", str_of(step, "id").unwrap_or("?"));
        if words.iter().collect::<HashSet<_>>().len() >= LINT_LIMITS.duplicate_min_words {
            let copy = seen.iter().find(|other| {
                other.tour_id != tour_id
                    && repeats(&words, &other.words)
                    && repeats(&other.words, &words)
            });
            if let Some(copy) = copy {
                let title = note_title(step.get("note"));
                lint.add(
                    &Where::new(id.as_str(), LintElementKind::TourStep, "note"),
                    LintRule::DuplicateStep,
                    excerpt(if title.is_empty() { note } else { &title }),
                    format!("the same note as {}", copy.id),
                    format!(
                        "say it once: keep the step in one tour, and let this tour say what it adds (or point the reader to {})",
                        copy.tour_id
                    ),
                );
            }
        }
        seen.push(Seen { id, tour_id, words });
    }
}

/// Structural metadata is not authored prose. New string fields are checked unless explicitly structural.
const STRUCTURAL_TEXT_FIELDS: &[&str] = &[
    "schema",
    "id",
    "kind",
    "type",
    "role",
    "layout",
    "stubs",
    "anchors",
    "code",
    "provenance",
    "index",
    "change",
    "commit",
    "url",
    "parent",
    "members",
    "related",
    "from",
    "to",
    "via",
    "opens",
    "edge",
    "view",
    "root",
    "entryPoints",
    "include",
    "hidden",
    "edgeKinds",
    "excludeFiles",
    "boxText",
    "render",
    "participants",
    "fromStep",
    "toStep",
    "step",
    "focus",
    "primary",
];

/// Walk all authored strings, including nested frame/transition labels and future schema text fields.
fn placeholder_checks(lint: &mut Linter, explainer: &Explainer) {
    fn kind_of(key: &str) -> Option<LintElementKind> {
        match key {
            "nodes" => Some(LintElementKind::Node),
            "edges" => Some(LintElementKind::Edge),
            "concepts" => Some(LintElementKind::Concept),
            "views" => Some(LintElementKind::View),
            "tours" => Some(LintElementKind::Tour),
            "frames" => Some(LintElementKind::Frame),
            _ => None,
        }
    }
    fn walk(lint: &mut Linter, value: &Value, place: &Where) {
        match value {
            Value::String(text) => lint.todos(place, Some(text.as_str())),
            Value::Array(items) => {
                for (i, item) in items.iter().enumerate() {
                    walk(lint, item, &place.field(format!("{}[{i}]", place.field)));
                }
            }
            Value::Object(item) => walk_record(lint, item, place),
            _ => {}
        }
    }
    fn walk_record(lint: &mut Linter, item: &JsonMap, place: &Where) {
        let owner = match str_of(item, "id") {
            None => place.clone(),
            Some(id) => Where {
                element_id: if place.kind == LintElementKind::TourStep {
                    format!("{}/{id}", place.element_id)
                } else {
                    id.to_string()
                },
                field: String::new(),
                // `{ ...where, elementId, field, view }`: a view the place had keeps its key, a new one comes last
                view: if place.kind == LintElementKind::View {
                    Some(id.to_string())
                } else {
                    place.view.clone()
                },
                view_after_field: place.view_after_field || place.kind == LintElementKind::View,
                ..place.clone()
            },
        };
        for (key, child) in js_entries(item) {
            let key = key.as_str();
            if STRUCTURAL_TEXT_FIELDS.contains(&key) {
                continue;
            }
            // Repository names come from package/git identity, even when the model uses one as a box label.
            if owner.kind == LintElementKind::Explainer && owner.field == "repo" && key == "name" {
                continue;
            }
            let kind = if key == "steps" {
                if owner.kind == LintElementKind::Tour {
                    LintElementKind::TourStep
                } else {
                    LintElementKind::Step
                }
            } else {
                kind_of(key).unwrap_or(owner.kind)
            };
            let field = if owner.field.is_empty() {
                key.to_string()
            } else {
                format!("{}.{key}", owner.field)
            };
            walk(
                lint,
                child,
                &Where {
                    kind,
                    field,
                    ..owner.clone()
                },
            );
        }
    }
    walk_record(
        lint,
        explainer,
        &Where::new("(explainer)", LintElementKind::Explainer, ""),
    );
}

/// First words that show a box sentence does not start with a verb ("This file …", "The dispatcher …").
const NOT_VERB_START: &[&str] = &["this", "the", "a", "an", "it", "these", "its", "here"];
/// Verbs too vague to say what a part does for the project.
const VAGUE_START: &[&str] = &["contains", "includes", "has", "handles", "manages"];

/// `map-box`: the explain map's box rules, on every box a graph view draws with its summary (`boxText: "summary"`):
/// a label of at most `map_label_words` words, and a sentence of at most `map_summary_chars` characters that starts
/// with a verb (not with an article, "This" or the file's own name). TODOs wait.
fn map_box_checks(lint: &mut Linter, explainer: &Explainer) {
    static EXTENSION: LazyLock<Regex> = LazyLock::new(|| js_re(r"\.[A-Za-z0-9_]{1,5}$"));
    static FILE_OR_DIR: LazyLock<Regex> = LazyLock::new(|| js_re(r"^(?:file|dir):"));
    let mut drawn: HashSet<&str> = HashSet::new();
    for view in list_of(explainer, "views") {
        let v = record(Some(view));
        if !is_graph(v) || str_of(v, "boxText") != Some("summary") {
            continue;
        }
        drawn.extend(string_items(v.get("include")));
    }
    for value in list_of(explainer, "nodes") {
        let node = record(Some(value));
        let Some(id) = str_of(node, "id") else {
            continue;
        };
        if !drawn.contains(id) {
            continue;
        }
        let label = str_of(node, "label");
        let without_prefix = FILE_OR_DIR.replace(id, "");
        let own = without_prefix.rsplit('/').next().unwrap_or("").to_string();
        if let Some(label) = label.filter(|label| !has_todo(label)) {
            let count = words(&mask(label).text).len();
            let bare_label = label.replace('`', "");
            let bare = js_trim(&bare_label);
            if label.contains('`') || EXTENSION.is_match(bare) || bare == own {
                lint.add(
                    &Where::new(id, LintElementKind::Node, "label"),
                    LintRule::MapBox,
                    excerpt(label),
                    "a file name: name what it does in 2-5 everyday words".to_string(),
                    "name what the part does for the project (\"Job queue\", not `queue.rs`)",
                );
            } else if count > LINT_LIMITS.map_label_words {
                lint.add(
                    &Where::new(id, LintElementKind::Node, "label"),
                    LintRule::MapBox,
                    excerpt(label),
                    format!(
                        "{count} words (more than {}): a box on a map that shows summaries takes a label of 2-5 plain words",
                        LINT_LIMITS.map_label_words
                    ),
                    "name what the part does for the project in 2-5 everyday words (\"Job queue\", not `queue.rs`)",
                );
            }
        }
        let Some(summary) = str_of(node, "summary") else {
            continue;
        };
        if js_trim(summary).is_empty() || has_todo(summary) {
            continue;
        }
        let plain_summary = summary.replace('`', "");
        let plain = js_trim(&plain_summary);
        let first_word = split_ws(plain)[0];
        let first = first_word
            .strip_suffix([',', ':', ';'])
            .unwrap_or(first_word);
        let file = own.as_str();
        let lower = first.to_lowercase();
        let label_first = label.map(|label| {
            let bare = label.replace('`', "");
            split_ws(js_trim(&bare))[0].to_lowercase()
        });
        let mut problems: Vec<String> = Vec::new();
        let length = utf16_len(plain);
        if length > LINT_LIMITS.map_summary_chars {
            problems.push(format!(
                "{length} characters (more than {})",
                LINT_LIMITS.map_summary_chars
            ));
        }
        // the skill's box sentences start with a verb in the present, third person: Keeps, Runs, Answers, Is, Has
        if VAGUE_START.contains(&lower.as_str()) {
            problems.push(format!(
                "it starts with \"{first}\": say what it does for the project (\"Keeps …\", \"Answers …\")"
            ));
        } else if (lower.ends_with("ing") || lower.ends_with("ed")) && utf16_len(&lower) >= 4 {
            problems.push(format!(
                "it starts with \"{first}\", not a verb in the present"
            ));
        } else if label_first.as_deref() == Some(lower.as_str()) && !lower.ends_with('s') {
            problems.push(format!("it starts with \"{first}\", the label, not a verb"));
        } else if NOT_VERB_START.contains(&lower.as_str())
            || js_trim_start(summary).starts_with('`')
            || first == file
            || file.rfind('.').is_some_and(|dot| first == &file[..dot])
            || !lower.ends_with('s')
            || lower.ends_with("ss")
        {
            problems.push(format!("it starts with \"{first}\", not a verb"));
        }
        if problems.is_empty() {
            continue;
        }
        lint.add(
            &Where::new(id, LintElementKind::Node, "summary"),
            LintRule::MapBox,
            excerpt(summary),
            format!("{}: the box shows this sentence under its label", problems.join("; ")),
            "write one sentence of about 120 characters at most that starts with a verb and says what it does for the project (\"Keeps jobs in order until a worker takes one.\")",
        );
    }
}

/// File extensions that make a word the name of a code file (`design-words`).
static CODE_FILE: LazyLock<Regex> = LazyLock::new(|| {
    js_re(
        r"\.(?i-u:[cm]?[jt]sx?|py|go|java|kt|rb|rs|php|cs|swift|c|h|cc|cpp|json|ya?ml|toml|sql|sh)$",
    )
});

/// The first piece of code a text of the design level names, or `None`: a code span (example values aside), a
/// path (`core/registry/`, `src/retry/policy.ts`), a file name, or a word that looks like an identifier
/// (`code_like`: `retryPolicy`, `run_job`, `Queue.push`).
fn named_code(text: &str) -> Result<Option<String>, Error> {
    static PATH: LazyLock<Regex> =
        LazyLock::new(|| js_re(r"^[A-Za-z0-9_.@-]+(?:/[A-Za-z0-9_.@-]*)+$"));
    let masked = mask(text);
    let spans = counted_code_names(&masked)?;
    if let Some(span) = spans.first() {
        return Ok(Some(
            js_trim(span.trim_start_matches('`').trim_end_matches('`')).to_string(),
        ));
    }
    for raw in split_ws(&without_code(&masked.text)) {
        // `.replace(/^[("'*_[]+/, "").replace(/[)"'*_,;:!?\]]+$/, "").replace(/\.$/, "")`
        let word = raw.trim_start_matches(['(', '"', '\'', '*', '_', '[']);
        let word = word.trim_end_matches([')', '"', '\'', '*', '_', ',', ';', ':', '!', '?', ']']);
        let word = word.strip_suffix('.').unwrap_or(word);
        if word.is_empty() {
            continue;
        }
        let path = word.contains('/')
            && PATH.is_match(word)
            && (word.ends_with('/') || word.split('/').count() > 2 || word.contains(['.', '_']));
        // (a code literal alone is a plain word here: "true to the code", "or null")
        let why = code_like(word);
        if path || CODE_FILE.is_match(word) || why.is_some_and(|why| why != "a code literal") {
            return Ok(Some(word.to_string()));
        }
    }
    Ok(None)
}

/// The design level of a live guide (`tour:live` or `view:design` present; other guides are not checked):
/// `design-level` (a change across parts without one, the size of the design map, what may be on it, members that
/// are not files or folders, a file in two boxes, the steps `design` and `design-<slug>`, the risk), `design-words`
/// (code named in its top text) and `design-unassigned` (added source files in no box). The counts that need the
/// index (parts, folder members, changes) run with a `model`. All are warnings: a one-part change needs no level.
fn design_checks(
    lint: &mut Linter,
    explainer: &Explainer,
    model: Option<&ExplainerModel<'_>>,
) -> Result<(), Error> {
    static RISK: LazyLock<Regex> = LazyLock::new(|| js_re(r"(?:^|\n|\.\s+|\*\*)\s*Risk:"));
    let tour = list_of(explainer, "tours")
        .iter()
        .map(|t| record(Some(t)))
        .find(|t| str_of(t, "id") == Some(LIVE_TOUR_ID));
    let view = list_of(explainer, "views")
        .iter()
        .map(|v| record(Some(v)))
        .find(|v| str_of(v, "id") == Some(DESIGN_VIEW_ID));
    if tour.is_none() && view.is_none() {
        return Ok(());
    }
    // `new Map(...)`: the last entry of an id wins, in the place of the first
    let mut nodes: IndexMap<&str, &JsonMap> = IndexMap::new();
    for node in list_of(explainer, "nodes") {
        let node = record(Some(node));
        nodes.insert(str_of(node, "id").unwrap_or(""), node);
    }
    let steps: Vec<&JsonMap> = arr(tour.and_then(|tour| tour.get("steps")))
        .iter()
        .map(|step| record(Some(step)))
        .collect();
    let on_tour = Where::new(LIVE_TOUR_ID, LintElementKind::Tour, "steps");
    // `!change`: a change record that is missing, `null`, `false`, `0` or `""` is none
    let change = explainer
        .get("change")
        .filter(|change| js_truthy(Some(change)));

    let Some(view) = view else {
        let (Some(tour), Some(model), Some(change)) = (tour, model, change) else {
            return Ok(());
        };
        let parts = live_summary(model, change, None, None)?.parts.len();
        if parts >= LINT_LIMITS.design_parts {
            lint.add(
                &on_tour,
                LintRule::DesignLevel,
                excerpt(str_of(tour, "title").unwrap_or(LIVE_TOUR_ID)),
                format!("the change touches {parts} parts but the guide has no design level"),
                "add the design level (reference/live.md, \"The design level\"): grp:design-<slug> boxes with members, view:design, and the steps design and design-<slug>",
            );
        }
        return Ok(());
    };

    // the design map: its boxes and what may be on it
    let include = string_items(view.get("include"));
    let on_view = Where::new(DESIGN_VIEW_ID, LintElementKind::View, "include");
    if include.len() < LINT_LIMITS.design_min_boxes || include.len() > LINT_LIMITS.design_boxes {
        lint.add(
            &on_view,
            LintRule::DesignLevel,
            excerpt(&include.join(", ")),
            format!(
                "view:design has {} (keep {}-{})",
                plural(include.len(), "box", Some("boxes")),
                LINT_LIMITS.design_min_boxes,
                LINT_LIMITS.design_boxes
            ),
            "one box per design concept the change touches (a capability, a contract, an extension point); merge boxes that serve one job",
        );
    }
    for &id in &include {
        let node = nodes.get(id).copied();
        let outside = id.starts_with("grp:")
            && node.is_some_and(|node| node.contains_key("role"))
            && arr(node.and_then(|node| node.get("members"))).is_empty();
        let sketch = node.and_then(|node| node.get("sketch")) == Some(&Value::Bool(true));
        if is_design_box(id) || sketch || outside {
            continue;
        }
        lint.add(
            &on_view,
            LintRule::DesignLevel,
            id.to_string(),
            format!("{id} is on view:design but is not a design box (grp:design-<slug>), a sketch or an outside box"),
            "put files and folders in a design box's members; the folder maps show them one by one",
        );
    }
    let boxes: Vec<&str> = nodes
        .keys()
        .copied()
        .filter(|id| is_design_box(id) && include.contains(id))
        .collect();
    let mut owner: HashMap<String, &str> = HashMap::new();
    for &id in &boxes {
        let place = Where::new(id, LintElementKind::Node, "members");
        for member in arr(nodes.get(id).and_then(|node| node.get("members"))) {
            if member
                .as_str()
                .is_some_and(|member| member.starts_with("file:") || member.starts_with("dir:"))
            {
                continue;
            }
            let shown = js_string(Some(member));
            lint.add(
                &place,
                LintRule::DesignLevel,
                shown.clone(),
                format!("member {shown} of {id} is not a file: or dir: id"),
                "list the files (file:) and folders (dir:) that do the box's job; a folder member holds its new files too",
            );
        }
        let Some(model) = model else {
            continue;
        };
        for path in design_files(model, id) {
            let Some(first) = owner.get(&path).copied() else {
                owner.insert(path, id);
                continue;
            };
            lint.add(
                &place,
                LintRule::DesignLevel,
                path.clone(),
                format!("{path} is in two design boxes ({first}, {id}): give it to the one whose job it serves"),
                "a file is in one design box; a shared helper goes to the box that owns it",
            );
        }
    }

    // the tour that walks it
    let design = steps
        .iter()
        .copied()
        .find(|s| str_of(s, "id") == Some("design"));
    if let Some(tour) = tour {
        match design {
            Some(design) if str_of(design, "view") == Some(DESIGN_VIEW_ID) => {
                let note = str_of(design, "note").unwrap_or("");
                if !RISK.is_match(note) {
                    lint.add(
                        &Where::new(format!("{LIVE_TOUR_ID}/design"), LintElementKind::TourStep, "note"),
                        LintRule::DesignLevel,
                        excerpt(note),
                        "the design step names no risk: end it with \"Risk: …\"".to_string(),
                        "end the note with one sentence that starts \"Risk:\" and says what could break, or \"Risk: low, because …\"",
                    );
                }
            }
            _ => lint.add(
                &on_tour,
                LintRule::DesignLevel,
                excerpt(str_of(tour, "title").unwrap_or(LIVE_TOUR_ID)),
                "tour:live has no step design on view:design".to_string(),
                "after big-picture, add the step design on view:design: the design in one line, then Before/Now, then the risk",
            ),
        }
        if let (Some(model), Some(change)) = (model, change) {
            let ids: HashSet<Option<&str>> = steps.iter().map(|s| str_of(s, "id")).collect();
            for id in lift_change(model, change, &boxes)?.keys() {
                let step_id = design_step_id(id);
                if ids.contains(&Some(step_id.as_str())) {
                    continue;
                }
                lint.add(
                    &on_tour,
                    LintRule::DesignLevel,
                    id.to_string(),
                    format!("design box {id} changed but tour:live has no step {step_id}"),
                    format!(
                        "add the step {step_id} on view:design with {id} in focus: what changed in it, before and now, with at most 2 code ranges"
                    ),
                );
            }
        }
    }

    // its top text names no code: a manager reads it before any folder or file
    let mut top: Vec<(Where, Option<&Value>)> = vec![
        (
            Where::new(LIVE_TOUR_ID, LintElementKind::Tour, "title"),
            tour.and_then(|tour| tour.get("title")),
        ),
        (
            Where::new(LIVE_TOUR_ID, LintElementKind::Tour, "summary"),
            tour.and_then(|tour| tour.get("summary")),
        ),
        (
            Where::new(
                format!("{LIVE_TOUR_ID}/design"),
                LintElementKind::TourStep,
                "note",
            ),
            design.and_then(|design| design.get("note")),
        ),
    ];
    for &id in &boxes {
        let node = nodes.get(id);
        top.push((
            Where::new(id, LintElementKind::Node, "label"),
            node.and_then(|node| node.get("label")),
        ));
        top.push((
            Where::new(id, LintElementKind::Node, "summary"),
            node.and_then(|node| node.get("summary")),
        ));
    }
    for (place, text) in &top {
        let Some(text) = text.and_then(Value::as_str) else {
            continue;
        };
        if has_todo(text) {
            continue;
        }
        let Some(code) = named_code(text)? else {
            continue;
        };
        lint.add(
            place,
            LintRule::DesignWords,
            excerpt(&code),
            format!(
                "\"{}\" names code (a path, a code span or an identifier) in the top text of the design level",
                excerpt(&code)
            ),
            "say what the box is for in plain words; name code in the design-<slug> steps",
        );
    }

    let Some(model) = model else {
        return Ok(());
    };
    let unassigned = unassigned_files(model)?;
    if !unassigned.is_empty() {
        lint.add(
            &on_view,
            LintRule::DesignUnassigned,
            excerpt(&unassigned.join(", ")),
            format!(
                "{} {} in no design box: {}{}",
                plural(unassigned.len(), "added file", None),
                if unassigned.len() == 1 { "is" } else { "are" },
                unassigned.iter().take(8).cloned().collect::<Vec<_>>().join(", "),
                if unassigned.len() > 8 { ", ..." } else { "" }
            ),
            "add each to the box whose job it serves (a dir: member holds future files too), or leave it if it is incidental",
        );
    }
    Ok(())
}

/// The checks of `xpl lint` on one explainer, in document order (see the file comment). `model` adds the checks that
/// need the index (map counts, `many-ranges`, the design level's parts and files). `Err` is what the TypeScript
/// throws (see the file comment).
pub fn lint_explainer(
    explainer: &Explainer,
    model: Option<&ExplainerModel<'_>>,
) -> Result<LintResult, Error> {
    static OPENER: LazyLock<Regex> =
        LazyLock::new(|| js_re(r#"^[\s"'(*_]*(So|But|And|Also|Then)[\s,]"#));
    let items = || {
        list_of(explainer, "nodes")
            .iter()
            .chain(list_of(explainer, "concepts"))
    };
    // the code's own words: the labels and ids of boxes and concepts, and the boxes and lifelines views show
    let mut own: Vec<&str> = items()
        .flat_map(|item| {
            let item = record(Some(item));
            [
                str_of(item, "label").unwrap_or(""),
                str_of(item, "id").unwrap_or(""),
            ]
        })
        .collect();
    for view in list_of(explainer, "views") {
        let view = record(Some(view));
        own.extend(string_items(view.get("include")));
        own.extend(string_items(view.get("participants")));
        // the question a view answers is the reader's: "How does the error overlay work?"
        own.push(str_of(record(view.get("scope")), "question").unwrap_or(""));
    }
    // and the guide's title, and every file it links to (`src/client/overlay.ts`)
    own.push(str_of(explainer, "title").unwrap_or(""));
    let sites = collect_anchors(explainer);
    for site in &sites {
        if let Some(file) = site.anchor.get("file").and_then(Value::as_str) {
            own.push(file);
        }
    }
    let labels: Vec<String> = items()
        .map(|item| {
            str_of(record(Some(item)), "label")
                .unwrap_or("")
                .to_lowercase()
        })
        .filter(|label| !label.is_empty())
        .collect();
    let mut lint = Linter::new(own.iter().flat_map(|text| stems(text)).collect(), labels);
    let summaries = stored_summaries(explainer);
    let by_id = lookup(explainer);
    let has_change = explainer.get("change").is_some();
    let no_evidence = Evidence::default();

    let explainer_title = Where::new("(explainer)", LintElementKind::Explainer, "title");
    let title = str_of(explainer, "title");
    lint.title(&explainer_title, title, &no_evidence);
    lint.plain(&explainer_title, title, false);

    for tour_value in list_of(explainer, "tours") {
        let tour = record(Some(tour_value));
        let tour_id = str_of(tour, "id").unwrap_or("(tour)");
        let at = |field: &str| Where::new(tour_id, LintElementKind::Tour, field);
        let title = str_of(tour, "title");
        lint.title(&at("title"), title, &no_evidence);
        lint.plain(&at("title"), title, false);
        // `summary` is optional (and newer than tours): read it defensively
        let most = LINT_LIMITS.summary_sentences;
        let range = format!("{}-{most} sentences", LINT_LIMITS.summary_min_sentences);
        match str_of(tour, "summary").filter(|summary| !js_trim(summary).is_empty()) {
            Some(summary) => {
                let room = most as i64 - sentences(&mask(summary).text).len() as i64;
                let masked = lint.prose(
                    &at("summary"),
                    Some(summary),
                    &ProseOptions {
                        sentence_room: Some(room),
                        evidence: Evidence {
                            change: has_change,
                            ..Evidence::default()
                        },
                        summary: false,
                    },
                );
                let count = masked.as_ref().map_or(0, |masked| sentences(&masked.text).len());
                if let Some(masked) = &masked {
                    code_heavy(
                        &mut lint,
                        &at("summary"),
                        summary,
                        masked,
                        LINT_LIMITS.summary_code_names,
                        "the summary",
                    )?;
                }
                if count > most {
                    lint.add(
                        &at("summary"),
                        LintRule::TourSummary,
                        excerpt(summary),
                        format!("{count} sentences (more than {most})"),
                        format!(
                            "keep the summary to {range}; move the rest into the steps (two sentences joined into one over {} words is a long-sentence finding)",
                            LINT_LIMITS.sentence_words
                        ),
                    );
                } else if count < LINT_LIMITS.summary_min_sentences {
                    lint.add(
                        &at("summary"),
                        LintRule::TourSummary,
                        excerpt(summary),
                        format!(
                            "{} (fewer than {})",
                            plural(count, "sentence", None),
                            LINT_LIMITS.summary_min_sentences
                        ),
                        format!(
                            "write {range}: the answer first, then up to four reasons; for a change: what behaves differently, the risk, the tests"
                        ),
                    );
                }
            }
            None => lint.add(
                &at("summary"),
                LintRule::TourSummary,
                excerpt(title.unwrap_or(tour_id)),
                "no summary: readers see the summary first, under the tour title".to_string(),
                format!(
                    "add {range}: the answer first, then up to four reasons; for a change: what behaves differently, the risk, the tests"
                ),
            ),
        }
        order_checks(&mut lint, tour_id, tour, &by_id, has_change);
        let talk = is_talk(tour);
        for (index, step_value) in arr(tour.get("steps")).iter().enumerate() {
            let step = record(Some(step_value));
            let place = Where::new(
                format!("{tour_id}/{}", str_of(step, "id").unwrap_or("?")),
                LintElementKind::TourStep,
                "note",
            );
            let note = str_of(step, "note");
            // a draft's step (its note a TODO) is judged once it is written, like code-heavy and long-note
            if !has_todo(note.unwrap_or("")) {
                far_ranges(&mut lint, &place, step, &by_id);
                if let Some(model) = model {
                    many_ranges(&mut lint, &place, step, &by_id, model)?;
                }
            }
            let Some(note) = note.filter(|note| !js_trim(note).is_empty()) else {
                lint.add(
                    &place,
                    LintRule::UntitledStep,
                    format!("step {}", index + 1),
                    format!("no note: the viewer can only call it \"Step {}\"", index + 1),
                    "write a note that starts with \"### <plain title>\", a short phrase that says what happens here",
                );
                continue;
            };
            let evidence = Evidence {
                names: evidence_names(step, &by_id),
                change: has_change,
                anchored: false,
            };
            let lines: Vec<&str> = note.split('\n').collect();
            let first = lines.iter().position(|line| !js_trim(line).is_empty());
            let heading = HEADING.captures(first.map_or("", |first| lines[first]));
            let mut body = note.to_string();
            let heading_text = heading
                .as_ref()
                .map(|h| h.get(1).map_or("", |m| m.as_str()));
            if let Some(text) = heading_text.filter(|text| !js_trim(text).is_empty()) {
                // a heading is a title, checked like the body: a claim in it names the part that proves it
                lint.title(&place.field("note heading"), Some(text), &evidence);
                // (a heading was found, so there is a first line)
                body = lines[first.map_or(0, |first| first + 1)..].join("\n");
            } else if !sentence_title(note) {
                lint.add(
                    &place,
                    LintRule::UntitledStep,
                    excerpt(note),
                    format!(
                        "no \"### title\" line, and the first sentence is too long to be a title (over {} characters) or is not a sentence: the viewer shows it cut short, or \"Step N\"",
                        LINT_LIMITS.title_sentence_chars
                    ),
                    "start the note with \"### <plain title>\", a short phrase that says what happens here",
                );
            } else {
                let prefix = PLACEHOLDER_PREFIX
                    .captures(note)
                    .and_then(|c| c.get(1))
                    .map(|m| m.as_str());
                lint.add(
                    &place,
                    LintRule::NoteHeading,
                    excerpt(note),
                    format!(
                        "no \"### title\" line: the viewer has to make a title from the text{}",
                        prefix.map_or(String::new(), |prefix| format!(
                            ", and the note starts with \"{prefix}:\", a placeholder"
                        ))
                    ),
                    format!(
                        "start the note with \"### <plain title>\", a short phrase that says what happens here{}",
                        prefix.map_or(String::new(), |prefix| format!(" (instead of \"{prefix}:\")"))
                    ),
                );
            }
            let Some(masked) = lint.prose(
                &place,
                Some(&body),
                &ProseOptions {
                    evidence,
                    ..ProseOptions::default()
                },
            ) else {
                continue;
            };
            let note_sentences = sentences(&masked.text);
            let opener = if heading.is_some() {
                OPENER.captures(note_sentences.first().map_or("", String::as_str))
            } else {
                None
            };
            let body_trimmed = js_trim(&body);
            if let Some(opener) = opener {
                lint.add(
                    &place,
                    LintRule::ConnectorStart,
                    excerpt(body_trimmed),
                    format!(
                        "the note starts with \"{}\", which leans on the heading or the step before",
                        &opener[1]
                    ),
                    "state the fact on its own: \"The map needs an index first\", not \"So the map needs an index first\"",
                );
            }
            let body_length = utf16_len(body_trimmed);
            if talk && body_length > LINT_LIMITS.talk_note_chars && !has_todo(&body) {
                lint.add(
                    &place,
                    LintRule::LongTalkNote,
                    excerpt(body_trimmed),
                    format!(
                        "{body_length} characters under the title (more than {}): Present sets this caption in its smaller type, and it may scroll",
                        LINT_LIMITS.talk_note_chars
                    ),
                    "in a talk, say one thing per step in one or two short sentences; the speaker says the rest",
                );
            }
            let body_words = words(&masked.text).len();
            if body_words > LINT_LIMITS.note_words && !has_todo(&body) {
                lint.add(
                    &place,
                    LintRule::LongNote,
                    excerpt(body_trimmed),
                    format!("{body_words} words (more than {})", LINT_LIMITS.note_words),
                    "keep the one point of this step in 1-3 short sentences; move details into the summary or detail of a box",
                );
            }
            let architecture = is_architecture_view(
                by_id.views.get(str_of(step, "view").unwrap_or("")).copied(),
                &by_id,
            );
            code_heavy(
                &mut lint,
                &place,
                &body,
                &masked,
                if architecture {
                    LINT_LIMITS.architecture_code_names
                } else {
                    LINT_LIMITS.note_code_names
                },
                if architecture {
                    "a note on an architecture map"
                } else {
                    "a note"
                },
            )?;
            // say it once: a note sentence that repeats the summary of something the step focuses
            let note_words: Vec<(String, Vec<String>)> = note_sentences
                .into_iter()
                .map(|s| {
                    let words = content_words(&s, &masked.spans);
                    (s, words)
                })
                .collect();
            for focus in string_items(step.get("focus")) {
                let Some(summary) = summaries.get(focus) else {
                    continue;
                };
                let other = mask(summary);
                let summary_words: Vec<Vec<String>> = sentences(&other.text)
                    .iter()
                    .map(|s| content_words(s, &other.spans))
                    .collect();
                let repeated = note_words
                    .iter()
                    .find(|(_, words)| summary_words.iter().any(|w| repeats(words, w)));
                if let Some((text, _)) = repeated {
                    lint.add(
                        &place,
                        LintRule::RepeatsSummary,
                        excerpt(&unmask(text, &masked.spans)),
                        format!("repeats the summary of {focus}, which the reader sees next to the note"),
                        "say something the summary does not (why it matters here, what to look at), or drop the sentence",
                    );
                }
            }
        }
    }

    for view_value in list_of(explainer, "views") {
        let view = record(Some(view_value));
        let view_id = str_of(view, "id").unwrap_or("(view)");
        let view_title = Where::new(view_id, LintElementKind::View, "title");
        let title = str_of(view, "title");
        lint.title(&view_title, title, &no_evidence);
        lint.plain(&view_title, title, false);
        let view_type = str_of(view, "type");
        if view_type != Some("sequence") && view_type != Some("flow") {
            continue;
        }
        for step_value in arr(view.get("steps")) {
            let step = record(Some(step_value));
            let step_id = str_of(step, "id").unwrap_or("?");
            let at = |field: &str| {
                Where::in_view(
                    step_id,
                    LintElementKind::Step,
                    Some(view_id.to_string()),
                    field,
                )
            };
            let label = str_of(step, "label");
            if let Some(label) = label {
                if view_type == Some("flow") && !js_trim(label).is_empty() && !has_todo(label) {
                    if let Some(why) = code_like_title(label) {
                        lint.add(
                            &at("label"),
                            LintRule::FlowLabelCode,
                            excerpt(label),
                            format!("a flow stage written as code ({why})"),
                            "name the stage in plain words (\"Check the port\", \"Pick a handler\"); the code shows the call",
                        );
                    }
                }
            }
            lint.plain(&at("label"), label, true);
            let summary = str_of(step, "summary");
            lint.prose(
                &at("summary"),
                summary,
                &ProseOptions {
                    evidence: Evidence {
                        anchored: has_anchors(step),
                        ..Evidence::default()
                    },
                    summary: true,
                    sentence_room: None,
                },
            );
            lint.summary_marks(&at("summary"), summary);
            lint.summary_length(&at("summary"), summary);
        }
    }

    let element = |lint: &mut Linter, kind: LintElementKind, value: &Value| {
        let item = record(Some(value));
        let id = str_of(item, "id").map_or_else(|| format!("({})", kind.as_str()), str::to_string);
        // the labels of groups and concepts are titles a person chose; other labels name code
        let titled = kind == LintElementKind::Concept || id.starts_with("grp:");
        // an element with anchors carries its evidence: the reader opens the code from the text
        let evidence = Evidence {
            anchored: has_anchors(item),
            ..Evidence::default()
        };
        let at = |field: &str| Where::new(id.as_str(), kind, field);
        let label = str_of(item, "label");
        if titled {
            lint.title(&at("label"), label, &evidence);
        }
        lint.plain(&at("label"), label, !titled);
        let summary = str_of(item, "summary");
        lint.prose(
            &at("summary"),
            summary,
            &ProseOptions {
                evidence: evidence.clone(),
                summary: true,
                sentence_room: None,
            },
        );
        lint.summary_marks(&at("summary"), summary);
        lint.summary_length(&at("summary"), summary);
        let detail = str_of(item, "detail");
        lint.prose(
            &at("detail"),
            detail,
            &ProseOptions {
                evidence,
                ..ProseOptions::default()
            },
        );
        lint.detail_length(&at("detail"), detail);
    };
    for node in list_of(explainer, "nodes") {
        element(&mut lint, LintElementKind::Node, node);
    }
    for edge in list_of(explainer, "edges") {
        element(&mut lint, LintElementKind::Edge, edge);
    }
    for concept in list_of(explainer, "concepts") {
        element(&mut lint, LintElementKind::Concept, concept);
    }

    structure_checks(&mut lint, explainer);
    map_box_checks(&mut lint, explainer);
    map_checks(&mut lint, explainer, &by_id, model);
    change_checks(&mut lint, explainer, &by_id);
    design_checks(&mut lint, explainer, model)?;
    placeholder_checks(&mut lint, explainer);

    Ok(LintResult {
        findings: lint.findings,
        checked: lint.checked,
    })
}
