//! Editing commands, input rules and undo/redo on top of the document model.
//! Layout-independent; cursor movement that needs line geometry lives in `layout`.
use super::model::*;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EditKind { Typing, Delete, Other }

type Snapshot = (Doc, Sel, Option<Marks>);

struct Step {
    id: u64,
    snapshot: Snapshot,
    marks_only: bool,
}

pub struct Editor {
    pub doc: Doc,
    pub sel: Sel,
    /// Marks toggled at a collapsed caret, applied to the next typed text.
    pub stored: Option<Marks>,
    undo: VecDeque<(Step, usize)>,
    redo: Vec<Step>,
    undo_bytes: usize,
    history_budget: Option<usize>,
    last: Option<(EditKind, Instant)>,
    /// Preferred x for vertical caret movement.
    pub goal_x: Option<f32>,
    /// Bumped on every change (drives relayout and "dirty" checks).
    pub version: u64,
    /// Plain text only: no markdown-style input rules.
    pub plain: bool,
}

impl Default for Editor {
    fn default() -> Self { Editor::new(Doc::default()) }
}

const HISTORY: usize = 300;

impl Editor {
    pub fn new(doc: Doc) -> Self {
        let mut d = doc;
        d.fix();
        Editor { doc: d, sel: Sel::default(), stored: None, undo: VecDeque::new(), redo: vec![],
            undo_bytes: 0, history_budget: None, last: None, goal_x: None, version: 1, plain: false }
    }

    pub(crate) fn with_history_budget(mut self, bytes: usize) -> Self {
        self.history_budget = Some(bytes);
        self
    }

    /// Replace the whole document (opening the composer); clears history.
    pub fn load(&mut self, doc: Doc) {
        let budget = self.history_budget;
        *self = Editor::new(doc);
        self.history_budget = budget;
    }

    // ------------------------------------------------------------ history

    pub fn checkpoint(&mut self, k: EditKind) {
        self.checkpoint_step(k, false);
    }

    fn checkpoint_step(&mut self, k: EditKind, marks_only: bool) {
        let now = Instant::now();
        let merge = matches!(k, EditKind::Typing | EditKind::Delete)
            && self.last.is_some_and(|(lk, t)| lk == k && now.duration_since(t) < Duration::from_millis(1200));
        if !merge {
            self.push_checkpoint(marks_only);
        }
        self.redo.clear();
        self.last = Some((k, now));
        self.version += 1;
    }

    /// End the current typing group (caret moved by the user, etc.).
    pub fn break_group(&mut self) { self.last = None; }

    pub fn can_undo(&self) -> bool { !self.undo.is_empty() }
    pub fn can_redo(&self) -> bool { !self.redo.is_empty() }

    pub(crate) fn history_step(&self, redo: bool) -> Option<u64> {
        if redo { self.redo.last().map(|step| step.id) } else { self.undo.back().map(|(step, _)| step.id) }
    }

    pub(crate) fn has_history_step(&self, id: u64) -> bool {
        self.undo.iter().any(|(step, _)| step.id == id) || self.redo.iter().any(|step| step.id == id)
    }

    /// An automatic signature change is outside body editing. Rebase the text history so
    /// undoing a paragraph cannot put the previous sender's signature back.
    pub(crate) fn rebase_signature(&mut self, change: &crate::compose::SignatureChange) {
        if !change.apply(&mut self.doc, &mut self.sel) { return; }
        let undo = std::mem::take(&mut self.undo);
        self.undo_bytes = 0;
        for (mut step, _) in undo {
            change.apply(&mut step.snapshot.0, &mut step.snapshot.1);
            self.push_undo(step);
        }
        for step in &mut self.redo {
            change.apply(&mut step.snapshot.0, &mut step.snapshot.1);
        }
        self.break_group();
        self.version = self.version.wrapping_add(1);
    }

    pub fn undo(&mut self) -> bool {
        let Some((Step { id, snapshot: (d, s, marks), marks_only }, bytes)) = self.undo.pop_back() else { return false };
        self.undo_bytes -= bytes;
        self.redo.push(Step { id, snapshot: (std::mem::replace(&mut self.doc, d), self.sel, self.stored.take()), marks_only });
        self.sel = s;
        self.after_change();
        self.stored = marks;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(Step { id, snapshot: (d, s, marks), marks_only }) = self.redo.pop() else { return false };
        let old = std::mem::replace(&mut self.doc, d);
        let stored = self.stored.take();
        self.push_undo(Step { id, snapshot: (old, self.sel, stored), marks_only });
        self.sel = s;
        self.after_change();
        self.stored = marks;
        true
    }

    fn push_checkpoint(&mut self, marks_only: bool) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_STEP: AtomicU64 = AtomicU64::new(1);
        self.push_undo(Step {
            id: NEXT_STEP.fetch_add(1, Ordering::Relaxed),
            snapshot: (self.doc.clone(), self.sel, self.stored.clone()),
            marks_only,
        });
    }

    fn push_undo(&mut self, step: Step) {
        let doc = &step.snapshot.0;
        // Bytes shared by Arc (image payloads) are not copied into each snapshot.
        let bytes = self.history_budget.map_or(0, |_| {
            std::mem::size_of_val(doc.blocks.as_slice()) + doc.blocks.iter().map(|block| {
                let content = match &block.kind {
                    Kind::Quoted { html, text, .. } => html.len() + text.len(),
                    Kind::Image(i) => i.src.len() + i.alt.len() + i.name.len() + i.mime.len()
                        + i.cid.as_ref().map_or(0, String::len) + i.blob_id.as_ref().map_or(0, String::len),
                    _ => 0,
                };
                content + std::mem::size_of_val(block.runs.as_slice()) + block.runs.iter().map(|r| {
                    r.text.len() + [&r.marks.link, &r.marks.color, &r.marks.highlight]
                        .into_iter().flatten().map(String::len).sum::<usize>()
                }).sum::<usize>()
            }).sum::<usize>()
        });
        self.undo.push_back((step, bytes));
        self.undo_bytes += bytes;
        while self.undo.len() > HISTORY || (self.undo.len() > 1
            && self.history_budget.is_some_and(|budget| self.undo_bytes > budget)) {
            if let Some((_, old)) = self.undo.pop_front() { self.undo_bytes -= old; }
        }
    }

    fn after_change(&mut self) {
        self.last = None;
        self.stored = None;
        self.version += 1;
        self.sel.anchor = self.doc.clamp(self.sel.anchor);
        self.sel.focus = self.doc.clamp(self.sel.focus);
    }

    // ------------------------------------------------------------ selection

    pub fn set_caret(&mut self, p: Pos) {
        self.select(p, p);
    }

    pub fn select(&mut self, anchor: Pos, focus: Pos) {
        let next = Sel { anchor: self.doc.clamp(anchor), focus: self.doc.clamp(focus) };
        if self.sel != next {
            while self.undo.back().is_some_and(|(step, _)| step.marks_only) {
                if let Some((_, bytes)) = self.undo.pop_back() { self.undo_bytes -= bytes; }
            }
            self.redo.retain(|step| !step.marks_only);
            self.stored = None;
        }
        self.sel = next;
        self.break_group();
    }

    pub fn select_all(&mut self) {
        self.select(Pos::new(0, 0), self.doc.end());
    }

    pub fn selected_text(&self) -> String {
        if self.sel.is_collapsed() { return String::new(); }
        self.doc.text_range(self.sel.start(), self.sel.end())
    }

    pub fn selected_blocks(&self) -> Vec<Block> {
        if self.sel.is_collapsed() { return vec![]; }
        self.doc.fragment(self.sel.start(), self.sel.end())
    }

    /// Select the word around `p`.
    pub fn select_word(&mut self, p: Pos) {
        let p = self.doc.clamp(p);
        let t = self.doc.blocks[p.b].text();
        let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '\'' || c == '-';
        let mut a = p.o;
        while a > 0 { let q = prev_char(&t, a); if t[q..a].chars().all(is_word) { a = q; } else { break; } }
        let mut b = p.o;
        while b < t.len() { let q = next_char(&t, b); if t[b..q].chars().all(is_word) { b = q; } else { break; } }
        if a == b && b < t.len() { b = next_char(&t, b); }
        self.select(Pos::new(p.b, a), Pos::new(p.b, b));
    }

    pub fn select_block(&mut self, b: usize) {
        let b = b.min(self.doc.blocks.len() - 1);
        self.select(Pos::new(b, 0), Pos::new(b, self.doc.blocks[b].len()));
    }

    // ------------------------------------------------------------ queries

    /// Marks that typed text would get now.
    pub fn current_marks(&self) -> Marks {
        if let Some(m) = &self.stored { return m.clone(); }
        let p = self.sel.focus;
        if self.sel.is_collapsed() {
            return self.doc.blocks[p.b].marks_at(p.o);
        }
        // selection: a mark is "on" if every selected run has it
        let (a, b) = (self.sel.start(), self.sel.end());
        let mut first: Option<Marks> = None;
        let mut all = [true; 5];
        for i in a.b..=b.b {
            let blk = &self.doc.blocks[i];
            if blk.kind.is_atomic() { continue; }
            let s = if i == a.b { a.o } else { 0 };
            let e = if i == b.b { b.o } else { blk.len() };
            for r in blk.runs_in(s, e) {
                if first.is_none() { first = Some(r.marks.clone()); }
                for (k, m) in [Mark::Bold, Mark::Italic, Mark::Underline, Mark::Strike, Mark::Code].into_iter().enumerate() {
                    all[k] &= m.get(&r.marks);
                }
            }
        }
        if first.is_none() && crate::compose::rich_editor_enabled() { return Marks::default(); }
        let mut m = first.unwrap_or_default();
        for (k, mk) in [Mark::Bold, Mark::Italic, Mark::Underline, Mark::Strike, Mark::Code].into_iter().enumerate() { mk.set(&mut m, all[k]); }
        m
    }

    pub fn focus_block(&self) -> &Block { &self.doc.blocks[self.sel.focus.b] }

    // ------------------------------------------------------------ text edits

    /// Delete the selection if any; returns true if something was deleted.
    fn delete_selection(&mut self) -> bool {
        if self.sel.is_collapsed() { return false; }
        let p = self.doc.delete(self.sel.start(), self.sel.end());
        self.sel = Sel::caret(p);
        true
    }

    pub fn insert_text(&mut self, text: &str) {
        if text.is_empty() { return; }
        let typing = text.chars().count() == 1;
        self.checkpoint(if typing { EditKind::Typing } else { EditKind::Other });
        let marks = self.current_marks();
        let stored = self.stored.take();
        self.delete_selection();
        let mut marks = stored.unwrap_or(if self.sel.is_collapsed() { self.doc.blocks[self.sel.focus.b].marks_at(self.sel.focus.o) } else { marks });
        marks.origin = super::model::TextOrigin::Authored;
        // a code block or table cell keeps newlines; elsewhere a multi-line text becomes paragraphs
        let p = if text.contains('\n') && !matches!(self.focus_block().kind, Kind::Code | Kind::Cell { .. }) {
            let blocks: Vec<Block> = text.split('\n').map(|l| Block::with_text(Kind::Para, l, marks.clone())).collect();
            self.doc.insert_blocks(self.sel.focus, blocks)
        } else {
            self.doc.insert_text(self.sel.focus, text, &marks)
        };
        self.sel = Sel::caret(p);
        self.goal_x = None;
        if typing && !self.plain { self.input_rules(text.chars().next().unwrap()); }
    }

    /// Markdown-style shortcuts applied as you type.
    fn input_rules(&mut self, c: char) {
        if self.block_input_rule(c) { return; }
        let p = self.sel.focus;
        let blk = &self.doc.blocks[p.b];
        if blk.kind == Kind::Code { return; }
        let t = blk.text();
        let before = &t[..p.o];
        // inline rules: **bold**, *italic*, `code`, ~~strike~~
        let rules: [(&str, Mark); 5] = [("**", Mark::Bold), ("__", Mark::Bold), ("~~", Mark::Strike), ("`", Mark::Code), ("*", Mark::Italic)];
        for (d, mark) in rules {
            if !before.ends_with(d) || !d.ends_with(c) { continue; }
            let close = before.len() - d.len();
            let Some(open) = before[..close].rfind(d) else { continue };
            let inner = &before[open + d.len()..close];
            if inner.is_empty() || inner.starts_with(' ') || inner.ends_with(' ') { continue; }
            if d == "*" && (inner.contains('*') || before[..open].ends_with('*')) { continue; }
            if d == "`" && inner.contains('`') { continue; }
            self.push_checkpoint(false);
            let b = &mut self.doc.blocks[p.b];
            b.cut(close, close + d.len());
            b.cut(open, open + d.len());
            let (s, e) = (open, close - d.len());
            b.map_marks(s, e, &|m| mark.set(m, true));
            self.sel = Sel::caret(Pos::new(p.b, e));
            let mut m = b.marks_at(e);
            mark.set(&mut m, false);
            self.stored = Some(m);
            self.last = None;
            return;
        }
    }

    fn block_input_rule(&mut self, c: char) -> bool {
        let p = self.sel.focus;
        let block = &self.doc.blocks[p.b];
        if c != ' ' || p.o == 0 || block.kind != Kind::Para { return false; }
        let text = block.text();
        let kind = match &text[..p.o - 1] {
            "#" => Kind::Heading(1),
            "##" => Kind::Heading(2),
            "###" => Kind::Heading(3),
            "-" | "*" | "+" => Kind::Bullet,
            ">" => Kind::Quote,
            "```" => Kind::Code,
            s if s.len() >= 2 && s.ends_with('.') && s[..s.len() - 1].chars().all(|c| c.is_ascii_digit()) => Kind::Ordered,
            _ => return false,
        };
        self.push_checkpoint(false);
        let block = &mut self.doc.blocks[p.b];
        block.cut(0, p.o);
        block.kind = kind;
        self.sel = Sel::caret(Pos::new(p.b, 0));
        self.stored = None;
        self.last = None;
        true
    }

    pub fn enter(&mut self, shift: bool) {
        self.enter_block(shift);
        self.normalize_indent();
    }

    fn enter_block(&mut self, shift: bool) {
        let marks = self.current_marks();
        self.checkpoint(EditKind::Other);
        self.delete_selection();
        let p = self.sel.focus;
        let kind = self.doc.blocks[p.b].kind.clone();
        let empty = self.doc.blocks[p.b].is_empty();
        if shift || matches!(kind, Kind::Cell { .. }) {
            let np = self.doc.insert_text(p, "\n", &marks);
            self.sel = Sel::caret(np);
            return;
        }
        if kind == Kind::Code {
            let text = self.doc.blocks[p.b].text();
            let line = text[..p.o].rsplit('\n').next().unwrap_or_default();
            let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
            // An empty final line may still contain the indentation from the previous Enter.
            if p.o == text.len() && indent == line.len() {
                let line_start = p.o - line.len();
                let block = &mut self.doc.blocks[p.b];
                block.cut(line_start.saturating_sub(1), p.o);
                self.stored = None;
                if line_start == 0 {
                    block.kind = Kind::Para;
                    self.sel = Sel::caret(Pos::new(p.b, 0));
                } else {
                    self.doc.blocks.insert(p.b + 1, Block::new(Kind::Para));
                    self.sel = Sel::caret(Pos::new(p.b + 1, 0));
                }
                return;
            }
            let np = self.doc.insert_text(p, &format!("\n{}", &line[..indent]), &Marks::default());
            self.sel = Sel::caret(np);
            return;
        }
        if empty && (kind.is_list() || kind == Kind::Quote) {
            let b = &mut self.doc.blocks[p.b];
            if kind.is_list() && b.indent > 0 { b.indent -= 1; } else { b.kind = Kind::Para; b.indent = 0; }
            return;
        }
        let np = self.doc.split(p);
        // carry the caret marks into the new block (minus links)
        let mut m = marks;
        m.link = None;
        self.stored = self.doc.blocks[np.b].is_empty().then_some(m);
        self.sel = Sel::caret(np);
    }

    pub fn backspace(&mut self, word: bool) {
        if !self.sel.is_collapsed() { self.checkpoint(EditKind::Delete); self.delete_selection(); return; }
        let p = self.sel.focus;
        let blk = &self.doc.blocks[p.b];
        if p.o > 0 {
            let t = blk.text();
            self.checkpoint(EditKind::Delete);
            let mut a = prev_char(&t, p.o);
            if word {
                while a > 0 && t[..a].ends_with(' ') { a = prev_char(&t, a); }
                while a > 0 { let q = prev_char(&t, a); if t[q..a].chars().all(|c| c.is_alphanumeric() || c == '_') { a = q; } else { break; } }
            }
            let np = self.doc.delete(Pos::new(p.b, a), p);
            self.sel = Sel::caret(np);
            return;
        }
        // at the start of a block
        let kind = blk.kind.clone();
        if kind.is_atomic() {
            self.checkpoint(EditKind::Other);
            self.doc.blocks.remove(p.b);
            self.doc.fix();
            self.sel = Sel::caret(self.doc.clamp(Pos::new(p.b.saturating_sub(if p.b > 0 { 1 } else { 0 }), usize::MAX)));
            if p.b < self.doc.blocks.len() && p.b > 0 { self.sel = Sel::caret(Pos::new(p.b - 1, self.doc.blocks[p.b - 1].len())); }
            return;
        }
        if kind.is_list() || matches!(kind, Kind::Quote | Kind::Heading(_) | Kind::Code) {
            if kind.is_list() {
                self.indent(-1);
                return;
            }
            self.checkpoint(EditKind::Other);
            let b = &mut self.doc.blocks[p.b];
            b.kind = Kind::Para;
            b.indent = 0;
            return;
        }
        if kind.is_cell() || p.b == 0 { return; }
        let prev = &self.doc.blocks[p.b - 1];
        if prev.kind.is_cell() {
            // leave the cell alone; just remove an empty paragraph after a table
            if self.doc.blocks[p.b].is_empty() && p.b + 1 < self.doc.blocks.len() {
                self.checkpoint(EditKind::Other);
                self.doc.blocks.remove(p.b);
            }
            self.sel = Sel::caret(Pos::new(p.b - 1, self.doc.blocks[p.b - 1].len()));
            return;
        }
        let (prev_atomic, l) = (prev.kind.is_atomic(), prev.len());
        self.checkpoint(EditKind::Other);
        if prev_atomic {
            self.doc.blocks.remove(p.b - 1);
            self.sel = Sel::caret(Pos::new(p.b - 1, 0));
            return;
        }
        // an empty paragraph merges "up"; otherwise the block joins the previous one
        let np = self.doc.delete(Pos::new(p.b - 1, l), Pos::new(p.b, 0));
        self.sel = Sel::caret(np);
    }

    pub fn delete_forward(&mut self, word: bool) {
        if !self.sel.is_collapsed() { self.checkpoint(EditKind::Delete); self.delete_selection(); return; }
        let p = self.sel.focus;
        let blk = &self.doc.blocks[p.b];
        let t = blk.text();
        if blk.kind.is_atomic() {
            self.checkpoint(EditKind::Other);
            self.doc.blocks.remove(p.b);
            self.doc.fix();
            self.sel = Sel::caret(self.doc.clamp(Pos::new(p.b, 0)));
            return;
        }
        if p.o < t.len() {
            self.checkpoint(EditKind::Delete);
            let mut e = next_char(&t, p.o);
            if word {
                while e < t.len() { let q = next_char(&t, e); if t[e..q].chars().all(|c| c.is_alphanumeric() || c == '_') { e = q; } else { break; } }
                while e < t.len() && t[e..].starts_with(' ') { e += 1; }
            }
            self.doc.delete(p, Pos::new(p.b, e));
            return;
        }
        if p.b + 1 >= self.doc.blocks.len() || blk.kind.is_cell() { return; }
        let next = &self.doc.blocks[p.b + 1];
        if next.kind.is_cell() { return; }
        let next_atomic = next.kind.is_atomic();
        self.checkpoint(EditKind::Other);
        if next_atomic { self.doc.blocks.remove(p.b + 1); self.doc.fix(); return; }
        self.doc.delete(p, Pos::new(p.b + 1, 0));
    }

    // ------------------------------------------------------------ formatting

    /// Apply `f` to the marks of the selection, or to the stored marks at a caret.
    fn map_selection_marks(&mut self, f: &dyn Fn(&mut Marks)) {
        if self.sel.is_collapsed() {
            let mut m = self.current_marks();
            let before = m.clone();
            f(&mut m);
            if m == before { return; }
            self.checkpoint_step(EditKind::Other, true);
            self.stored = Some(m);
            return;
        }
        let (a, b) = (self.sel.start(), self.sel.end());
        let changes = (a.b..=b.b).any(|i| {
            let block = &self.doc.blocks[i];
            if block.kind.is_atomic() { return false; }
            let s = if i == a.b { a.o } else { 0 };
            let e = if i == b.b { b.o } else { block.len() };
            block.runs_in(s, e).into_iter().any(|run| {
                let mut next = run.marks.clone();
                f(&mut next);
                next != run.marks
            })
        });
        if !changes { return; }
        self.checkpoint(EditKind::Other);
        for i in a.b..=b.b {
            let blk = &mut self.doc.blocks[i];
            if blk.kind.is_atomic() { continue; }
            let s = if i == a.b { a.o } else { 0 };
            let e = if i == b.b { b.o } else { blk.len() };
            blk.map_marks(s, e, f);
        }
    }

    pub fn toggle_mark(&mut self, mark: Mark) {
        let on = !mark.get(&self.current_marks());
        self.map_selection_marks(&move |m| mark.set(m, on));
    }

    pub fn set_color(&mut self, c: Option<String>) { self.map_selection_marks(&move |m| m.color = c.clone()); }
    pub fn set_highlight(&mut self, c: Option<String>) { self.map_selection_marks(&move |m| m.highlight = c.clone()); }
    pub fn set_size(&mut self, s: Option<u8>) { self.map_selection_marks(&move |m| m.size = s); }

    pub(crate) fn block_range(&self) -> std::ops::RangeInclusive<usize> {
        let (first, last) = (self.sel.start(), self.sel.end());
        first.b..=last.b - usize::from(last.b > first.b && last.o == 0)
    }

    pub(crate) fn block_is(&self, kind: &Kind) -> bool {
        self.doc.blocks[self.block_range()].iter().all(|b| &b.kind == kind)
    }

    /// Toggle a block type for every block in the selection.
    pub fn set_block(&mut self, kind: Kind) {
        if kind == Kind::Para && self.block_is(&kind) { return; }
        let r = self.block_range();
        let all = self.doc.blocks[r.clone()].iter().filter(|b| !b.kind.is_atomic() && !b.kind.is_cell()).all(|b| b.kind == kind);
        if !self.doc.blocks[r.clone()].iter().any(|b| !b.kind.is_atomic() && !b.kind.is_cell()) { return; }
        self.checkpoint(EditKind::Other);
        for i in r.clone() {
            let b = &mut self.doc.blocks[i];
            if b.kind.is_atomic() || b.kind.is_cell() { continue; }
            if all { b.kind = Kind::Para; b.indent = 0; } else {
                if !kind.is_list() { b.indent = 0; }
                b.kind = kind.clone();
            }
        }
        if kind == Kind::Code && !all && r.start() != r.end() {
            self.join_selected_code(r);
        }
        self.normalize_indent();
    }

    fn join_selected_code(&mut self, range: std::ops::RangeInclusive<usize>) {
        let first = *range.start();
        let count = *range.end() - first + 1;
        let mut blocks = Vec::<Block>::new();
        let mut positions = Vec::with_capacity(count);
        let mut length = 0;
        for mut block in self.doc.blocks.drain(range) {
            let offset = first + blocks.len();
            let block_len = block.len();
            if let Some(previous) = blocks.last_mut().filter(|previous| previous.kind == Kind::Code
                && block.kind == Kind::Code && previous.signature == block.signature) {
                positions.push(Pos::new(offset - 1, length + 1));
                previous.runs.push(Run { text: "\n".into(), marks: Marks::default() });
                previous.runs.append(&mut block.runs);
                length += 1 + block_len;
            } else {
                positions.push(Pos::new(offset, 0));
                blocks.push(block);
                length = block_len;
            }
        }
        let removed = count - blocks.len();
        for block in &mut blocks { block.normalize(); }
        self.doc.blocks.splice(first..first, blocks);
        for pos in [&mut self.sel.anchor, &mut self.sel.focus] {
            if let Some(start) = positions.get(pos.b - first) {
                *pos = Pos::new(start.b, start.o + pos.o);
            } else {
                pos.b -= removed;
            }
        }
    }

    pub fn set_align(&mut self, a: Align) {
        self.checkpoint(EditKind::Other);
        for i in self.block_range() { self.doc.blocks[i].align = a; }
    }

    pub(crate) fn can_indent(&self, delta: i32) -> bool {
        !self.indent_items(delta).is_empty()
    }

    fn indent_items(&self, delta: i32) -> Vec<std::ops::Range<usize>> {
        let mut items = Vec::new();
        let blocks = &self.doc.blocks;
        let range = self.block_range();
        let mut first = *range.start();
        while first <= *range.end() && delta != 0 {
            let root = &blocks[first];
            if !root.kind.is_list() {
                first += 1;
                continue;
            }
            let end = first + 1 + blocks[first + 1..].iter().take_while(|b| b.kind.is_list() && b.indent > root.indent).count();
            if delta < 0 || (first > 0 && blocks[first - 1].kind.is_list() && root.indent <= blocks[first - 1].indent
                && blocks[first..end].iter().all(|b| b.indent < 6)) {
                items.push(first..end);
            }
            first = end;
        }
        items
    }

    /// Indent (+1) or outdent (-1) list items; returns false if nothing to do.
    pub fn indent(&mut self, delta: i32) -> bool {
        let items = self.indent_items(delta);
        if items.is_empty() { return false; }
        self.checkpoint(EditKind::Other);
        for item in items {
            for b in &mut self.doc.blocks[item] {
                if delta > 0 { b.indent += 1; }
                else if b.indent > 0 { b.indent -= 1; }
                else { b.kind = Kind::Para; }
            }
        }
        self.normalize_indent();
        true
    }

    fn normalize_indent(&mut self) {
        let mut limit = 0;
        for b in &mut self.doc.blocks {
            if b.kind.is_list() {
                b.indent = b.indent.min(limit);
                limit = (b.indent + 1).min(6);
            } else {
                limit = 0;
            }
        }
    }

    pub fn clear_format(&mut self) {
        let (a, b) = (self.sel.start(), self.sel.end());
        let unstyled = self.doc.blocks[self.block_range()].iter().all(|blk| {
            blk.kind == Kind::Para && blk.align == Align::Left && blk.indent == 0
        });
        let plain = |marks: &Marks| *marks == Marks { link: marks.link.clone(), ..Default::default() };
        let plain = if self.sel.is_collapsed() {
            plain(&self.current_marks())
        } else {
            (a.b..=b.b).all(|i| {
                let blk = &self.doc.blocks[i];
                blk.runs_in(if i == a.b { a.o } else { 0 }, if i == b.b { b.o } else { blk.len() })
                    .iter().all(|run| plain(&run.marks))
            })
        };
        if unstyled && plain { return; }
        self.checkpoint_step(EditKind::Other, unstyled && self.sel.is_collapsed());
        if self.sel.is_collapsed() {
            self.stored = Some(Marks { link: self.current_marks().link, ..Default::default() });
        } else {
            for i in a.b..=b.b {
                let blk = &mut self.doc.blocks[i];
                if blk.kind.is_atomic() { continue; }
                let s = if i == a.b { a.o } else { 0 };
                let e = if i == b.b { b.o } else { blk.len() };
                blk.map_marks(s, e, &|m| *m = Marks { link: m.link.take(), ..Default::default() });
            }
        }
        for i in self.block_range() {
            let b = &mut self.doc.blocks[i];
            if let Kind::Cell { look, .. } = &mut b.kind {
                *look = None;
                b.align = Align::Left;
                continue;
            }
            if b.kind.is_atomic() { continue; }
            b.kind = Kind::Para;
            b.indent = 0;
            b.align = Align::Left;
        }
        self.normalize_indent();
    }

    /// Byte range of the link around a collapsed caret.
    pub fn link_range(&self) -> Option<(usize, usize, String)> {
        let p = self.sel.focus;
        let blk = &self.doc.blocks[p.b];
        let mut spans: Vec<(usize, usize, String)> = vec![];
        let mut acc = 0;
        for r in &blk.runs {
            let (s, e) = (acc, acc + r.text.len());
            acc = e;
            let Some(l) = &r.marks.link else { continue };
            match spans.last_mut() {
                Some(last) if last.1 == s && &last.2 == l => last.1 = e,
                _ => spans.push((s, e, l.clone())),
            }
        }
        spans.into_iter().find(|(s, e, _)| *s < p.o && p.o <= *e || (*s == 0 && p.o == 0 && *e > 0))
    }

    pub fn current_link(&self) -> Option<String> {
        if self.sel.is_collapsed() { return self.link_range().map(|x| x.2); }
        let (a, b) = (self.sel.start(), self.sel.end());
        let mut common = None;
        for i in a.b..=b.b {
            let blk = &self.doc.blocks[i];
            for run in blk.runs_in(if i == a.b { a.o } else { 0 }, if i == b.b { b.o } else { blk.len() }) {
                let link = run.marks.link.as_ref()?;
                if common.is_some_and(|old| old != link) { return None; }
                common = Some(link);
            }
        }
        common.cloned()
    }

    /// Set (or with an empty url, remove) a link on the selection / the link at the caret;
    /// with a collapsed caret outside a link, insert `text` (or the url) as a link.
    pub fn set_link(&mut self, url: &str, text: &str) {
        let url = url.trim();
        let link = if url.is_empty() { None } else {
            let Some(link) = super::html::link_url(url) else { return; };
            Some(link)
        };
        if self.sel.is_collapsed() {
            if let Some((s, e, old)) = self.link_range() {
                let b = self.sel.focus.b;
                if link.as_ref() == Some(&old) && (text.is_empty() || text == &self.doc.blocks[b].text()[s..e]) { return; }
                self.checkpoint(EditKind::Other);
                let blk = &mut self.doc.blocks[b];
                if !text.is_empty() && *text != blk.text()[s..e] {
                    let mut m = blk.marks_at(s + 1);
                    m.link = link;
                    blk.cut(s, e);
                    blk.insert(s, text, &m);
                    self.sel = Sel::caret(Pos::new(b, s + text.len()));
                } else {
                    let l = link.clone();
                    blk.map_marks(s, e, &move |m| m.link = l.clone());
                }
                return;
            }
            let Some(l) = link else { return };
            let t = if text.is_empty() { l.trim_start_matches("mailto:").to_string() } else { text.to_string() };
            self.checkpoint(EditKind::Other);
            let mut m = self.current_marks();
            m.link = Some(l);
            let p = self.doc.insert_text(self.sel.focus, &t, &m);
            self.sel = Sel::caret(p);
            let mut after = m.clone();
            after.link = None;
            self.stored = Some(after);
            return;
        }
        let (a, b) = (self.sel.start(), self.sel.end());
        if link.is_some() && a.b == b.b && !text.is_empty() && !text.contains('\n') && text != self.selected_text() {
            let reversed = self.sel.anchor > self.sel.focus;
            self.checkpoint(EditKind::Other);
            let block = &mut self.doc.blocks[a.b];
            let mut marks = block.marks_at(a.o + 1);
            marks.link = link;
            block.cut(a.o, b.o);
            block.insert(a.o, text, &marks);
            let end = Pos::new(a.b, a.o + text.len());
            self.sel = if reversed { Sel { anchor: end, focus: a } } else { Sel { anchor: a, focus: end } };
        } else {
            self.map_selection_marks(&move |m| m.link = link.clone());
        }
    }

    // ------------------------------------------------------------ blocks

    pub fn insert_blocks(&mut self, blocks: Vec<Block>) {
        if blocks.is_empty() { return; }
        self.checkpoint(EditKind::Other);
        self.delete_selection();
        let p = self.doc.insert_blocks(self.sel.focus, blocks);
        self.sel = Sel::caret(p);
    }

    /// A template's blocks at the caret, whole (see `Doc::insert_whole`); one undo step.
    pub fn insert_template_blocks(&mut self, blocks: Vec<Block>) {
        if blocks.is_empty() { return; }
        self.checkpoint(EditKind::Other);
        self.delete_selection();
        let p = self.doc.insert_whole(self.sel.focus, blocks);
        self.sel = Sel::caret(p);
    }

    pub fn insert_image(&mut self, img: ImageData) {
        self.insert_images(vec![img]);
    }

    pub(crate) fn insert_images(&mut self, images: Vec<ImageData>) {
        if images.is_empty() { return; }
        self.checkpoint(EditKind::Other);
        self.delete_selection();
        for image in images { self.insert_image_at_caret(image); }
    }

    fn insert_image_at_caret(&mut self, img: ImageData) {
        let p = self.sel.focus;
        let at = if self.doc.blocks[p.b].kind.is_cell() {
            // images go after the table
            self.doc.table_range(p.b).map(|r| r.end).unwrap_or(p.b + 1)
        } else if self.doc.blocks[p.b].is_empty() && !self.doc.blocks[p.b].kind.is_atomic() {
            self.doc.blocks.remove(p.b);
            p.b
        } else if p.o == 0 && !self.doc.blocks[p.b].kind.is_atomic() { p.b } else {
            let np = self.doc.split(p);
            np.b
        };
        self.doc.blocks.insert(at, Block::new(Kind::Image(img)));
        // always leave an empty paragraph after the image to keep typing in
        let next_empty = self.doc.blocks.get(at + 1).is_some_and(|b| b.kind == Kind::Para && b.is_empty());
        if !next_empty { self.doc.blocks.insert(at + 1, Block::new(Kind::Para)); }
        self.doc.fix();
        self.sel = Sel::caret(self.doc.clamp(Pos::new(at + 1, 0)));
    }

    pub fn insert_rule(&mut self) {
        self.checkpoint(EditKind::Other);
        let p = self.sel.focus;
        let np = if self.doc.blocks[p.b].kind.is_cell() { Pos::new(self.doc.table_range(p.b).map(|r| r.end).unwrap_or(p.b + 1), 0) } else { self.doc.split(p) };
        self.doc.blocks.insert(np.b, Block::new(Kind::Rule));
        self.doc.fix();
        self.sel = Sel::caret(Pos::new(np.b + 1, 0));
    }

    pub fn insert_table(&mut self, rows: u32, cols: u32) {
        self.checkpoint(EditKind::Other);
        self.delete_selection();
        let p = self.sel.focus;
        if self.doc.blocks[p.b].kind.is_cell() { return; }
        let mut at = if self.doc.blocks[p.b].is_empty() && !self.doc.blocks[p.b].kind.is_atomic() { self.doc.blocks.remove(p.b); p.b } else { self.doc.split(p).b };
        // a table that would start the message or follow a table keeps a line above it (`Doc::fix`)
        if at == 0 || self.doc.blocks[at - 1].kind.is_cell() {
            self.doc.blocks.insert(at, Block::new(Kind::Para));
            at += 1;
        }
        let t = self.doc.new_table_id();
        let mut cells = vec![];
        for r in 0..rows { for c in 0..cols { cells.push(Block::new(Kind::cell(t, r, c, r == 0))); } }
        let n = cells.len();
        for (k, c) in cells.into_iter().enumerate() { self.doc.blocks.insert(at + k, c); }
        if at + n >= self.doc.blocks.len() || self.doc.blocks[at + n].kind.is_atomic() { self.doc.blocks.insert(at + n, Block::new(Kind::Para)); }
        self.doc.fix();
        self.sel = Sel::caret(Pos::new(at, 0));
    }

    fn cell_pos(&self) -> Option<(std::ops::Range<usize>, u32, u32)> {
        let b = self.sel.focus.b;
        let r = self.doc.table_range(b)?;
        if let Kind::Cell { row, col, .. } = self.doc.blocks[b].kind { Some((r, row, col)) } else { None }
    }

    fn focus_cell(&mut self, start: usize, row: u32, col: u32) {
        let r = self.doc.table_range(start).unwrap_or(start..start + 1);
        let (_, cols) = self.doc.table_dims(&r);
        let i = (start + (row * cols + col) as usize).min(r.end - 1);
        self.sel = Sel::caret(Pos::new(i, self.doc.blocks[i].len()));
    }

    /// Table edits: "row-above", "row-below", "col-left", "col-right", "del-row", "del-col", "del-table", "header".
    pub fn table_op(&mut self, op: &str) -> bool {
        let Some((r, row, col)) = self.cell_pos() else { return false };
        self.checkpoint(EditKind::Other);
        let mut grid = self.doc.table_grid(&r);
        let cols = grid.first().map(|x| x.len()).unwrap_or(0);
        let col_widths: Vec<u16> = (0..cols).map(|c| {
            grid.iter().find_map(|rw| rw.get(c).map(|b| b.kind.cell_width()).filter(|&w| w > 0)).unwrap_or(0)
        }).collect();
        let has_widths = col_widths.iter().any(|&w| w > 0);
        let border_only = |src: &Block| {
            let borders = src.kind.cell_look().and_then(|l| l.borders)?;
            Some(std::sync::Arc::new(CellLook { borders: Some(borders), ..CellLook::default() }))
        };
        let blank_from = |w: u16, header: bool, src: Option<&Block>| Block::new(Kind::Cell {
            table: 0, row: 0, col: 0, header, width: w, look: src.and_then(border_only),
        });
        let row_is_header = |rw: &[Block]| rw.first().is_some_and(|b| matches!(b.kind, Kind::Cell { header: true, .. }));
        // Take a new row's borders from a body row when inserting relative to row 0 or a header
        // row, so a header's thick bottom border does not repeat on inserted body rows.
        let border_row = if row == 0 || grid.get(row as usize).is_some_and(|rw| row_is_header(rw)) {
            grid.iter().enumerate()
                .find(|&(ri, rw)| ri != row as usize && !row_is_header(rw))
                .map(|(ri, _)| ri)
                .unwrap_or(row as usize)
        } else {
            row as usize
        };
        let (mut nr, mut nc) = (row, col);
        match op {
            "row-above" => {
                let new_row = (0..cols).map(|c| blank_from(col_widths[c], false, grid.get(border_row).and_then(|rw| rw.get(c)))).collect();
                grid.insert(row as usize, new_row);
            }
            "row-below" => {
                let new_row = (0..cols).map(|c| blank_from(col_widths[c], false, grid.get(border_row).and_then(|rw| rw.get(c)))).collect();
                grid.insert(row as usize + 1, new_row);
                nr += 1;
            }
            "col-left" => {
                let w = if has_widths { col_widths.get(col as usize).copied().filter(|&w| w > 0).unwrap_or(80) } else { 0 };
                for (ri, rw) in grid.iter_mut().enumerate() {
                    let hdr = ri == 0 && matches!(rw[0].kind, Kind::Cell { header: true, .. });
                    let c = blank_from(w, hdr, rw.get(col as usize));
                    rw.insert(col as usize, c);
                }
            }
            "col-right" => {
                let w = if has_widths { col_widths.get(col as usize).copied().filter(|&w| w > 0).unwrap_or(80) } else { 0 };
                for (ri, rw) in grid.iter_mut().enumerate() {
                    let hdr = ri == 0 && matches!(rw[0].kind, Kind::Cell { header: true, .. });
                    let c = blank_from(w, hdr, rw.get(col as usize));
                    rw.insert(col as usize + 1, c);
                }
                nc += 1;
            }
            "del-row" => { grid.remove(row as usize); nr = nr.min(grid.len().saturating_sub(1) as u32); }
            "del-col" => { for rw in grid.iter_mut() { rw.remove(col as usize); } nc = nc.min(cols.saturating_sub(2) as u32); }
            "header" => {
                let on = !matches!(grid[0][0].kind, Kind::Cell { header: true, .. });
                for c in grid[0].iter_mut() {
                    if let Kind::Cell { header, .. } = &mut c.kind { *header = on; }
                }
            }
            "del-table" => { grid.clear(); }
            _ => return false,
        }
        if grid.is_empty() || grid[0].is_empty() {
            let start = r.start;
            self.doc.blocks.drain(r);
            if start >= self.doc.blocks.len() || self.doc.blocks[start].kind.is_cell() { self.doc.blocks.insert(start.min(self.doc.blocks.len()), Block::new(Kind::Para)); }
            self.doc.fix();
            self.sel = Sel::caret(self.doc.clamp(Pos::new(start, 0)));
            return true;
        }
        let start = self.doc.set_table(r, grid);
        self.focus_cell(start, nr, nc);
        true
    }

    /// Tab / Shift+Tab inside a table: move between cells (adding a row at the end).
    pub fn cell_tab(&mut self, back: bool) -> bool {
        let Some((r, row, col)) = self.cell_pos() else { return false };
        let (rows, cols) = self.doc.table_dims(&r);
        let idx = row * cols + col;
        if back {
            if idx == 0 { return true; }
            let i = r.start + idx as usize - 1;
            self.select(Pos::new(i, 0), Pos::new(i, self.doc.blocks[i].len()));
            return true;
        }
        if idx + 1 >= rows * cols {
            self.table_op("row-below");
            let i = self.sel.focus.b - (self.sel.focus.b - self.doc.table_range(self.sel.focus.b).unwrap().start) % cols as usize;
            self.sel = Sel::caret(Pos::new(i, 0));
            return true;
        }
        let i = r.start + idx as usize + 1;
        self.select(Pos::new(i, 0), Pos::new(i, self.doc.blocks[i].len()));
        true
    }

    /// Replace the selection (or the whole editable body if nothing is selected) with plain text.
    /// The quoted original and anything after it are kept.
    pub fn replace_text(&mut self, text: &str, whole: bool) {
        self.checkpoint(EditKind::Other);
        let blocks: Vec<Block> = text.trim_end().split('\n').map(Block::para).collect();
        if whole {
            let end = self.doc.blocks.iter().position(|b| matches!(b.kind, Kind::Quoted { .. })).unwrap_or(self.doc.blocks.len());
            // keep a reply header line ("On … wrote:") right before the quote
            let end = if end < self.doc.blocks.len() && end > 0 && self.doc.blocks[end - 1].text().trim_end().ends_with(':') { end - 1 } else { end };
            let tail: Vec<Block> = self.doc.blocks.drain(end..).collect();
            let n = blocks.len();
            self.doc.blocks = blocks;
            if !tail.is_empty() { self.doc.blocks.push(Block::new(Kind::Para)); }
            self.doc.blocks.extend(tail);
            self.doc.fix();
            let last = n - 1;
            self.sel = Sel::caret(Pos::new(last, self.doc.blocks[last].len()));
            return;
        }
        self.delete_selection();
        let p = self.doc.insert_blocks(self.sel.focus, blocks);
        self.sel = Sel::caret(p);
    }

    /// Set the display size of the image block `b` (0 = natural). `undo` records one undo step
    /// (the first change of a resize drag); later steps of the same drag pass false.
    pub fn resize_image(&mut self, b: usize, w: u32, h: u32, undo: bool) -> bool {
        let Some(Kind::Image(image)) = self.doc.blocks.get(b).map(|x| &x.kind) else { return false; };
        if (image.width, image.height) == (w, h) { return false; }
        if undo { self.checkpoint(EditKind::Other); } else { self.version += 1; }
        if let Some(Kind::Image(img)) = self.doc.blocks.get_mut(b).map(|x| &mut x.kind) { img.width = w; img.height = h; }
        true
    }

    /// Replace the whole document as one undo step (HTML source view); `undo` false updates in place.
    pub fn replace_doc(&mut self, doc: Doc, undo: bool) {
        if undo { self.checkpoint(EditKind::Other); } else { self.version += 1; }
        self.doc = doc;
        self.doc.fix();
        self.sel.anchor = self.doc.clamp(self.sel.anchor);
        self.sel.focus = self.doc.clamp(self.sel.focus);
    }

    /// Replace the text between two positions of one block (spelling suggestions).
    pub fn replace_range(&mut self, a: Pos, b: Pos, text: &str) {
        self.select(a, b);
        self.insert_text(text);
    }

    /// Applies a reviewable plain-text suggestion without interpreting it as markup or typing
    /// shortcuts. Preserve the surrounding runs, the first block's style, and common marks.
    pub(crate) fn replace_suggestion(&mut self, a: Pos, b: Pos, text: &str, past_link: bool) {
        self.select(a, b);
        self.replace_text_range(self.sel, text, EditKind::Other, past_link);
    }

    /// Apply plain input (typing, deletion, paste or an IME commit) as one document edit.
    /// The history records the real selection, including when a deletion supplies a larger range.
    pub(crate) fn edit_text(&mut self, range: Sel, text: &str, kind: EditKind) {
        self.replace_text_range(range, text, kind, false);
        if kind == EditKind::Typing && text == " " && !self.plain {
            self.block_input_rule(' ');
        }
        self.normalize_indent();
    }

    fn replace_text_range(&mut self, range: Sel, text: &str, kind: EditKind, past_link: bool) {
        let before = std::mem::replace(&mut self.sel, range);
        let mut marks = self.current_marks();
        marks.origin = super::model::TextOrigin::Authored;
        if past_link { marks.link = None; }
        self.sel = before;
        self.checkpoint(kind);
        self.sel = range;
        self.delete_selection();
        let mut at = self.sel.focus;
        let kind = self.doc.blocks[at.b].kind.clone();
        // a code block or table cell keeps newlines (a cell split in two would be two cells in
        // one place)
        if matches!(kind, Kind::Code | Kind::Cell { .. }) {
            at = self.doc.insert_text(at, text, &marks);
        } else {
            for (i, line) in text.split('\n').enumerate() {
                if i != 0 {
                    at = self.doc.split(at);
                }
                at = self.doc.insert_text(at, line, &marks);
            }
        }
        self.sel = Sel::caret(at);
        self.stored = if self.doc.blocks[at.b].is_empty() { Some(marks) } else { None };
        self.goal_x = None;
    }

    pub fn toggle_quoted(&mut self, b: usize) {
        if let Some(Kind::Quoted { open, .. }) = self.doc.blocks.get_mut(b).map(|x| &mut x.kind) { *open = !*open; self.version += 1; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn excel_merged_title() -> Editor {
        let excel = "Version:0.9\r\nStartHTML:0000000105\r\nEndHTML:0000000900\r\nStartFragment:0000000250\r\nEndFragment:0000000800\r\n\
            <html><head><style><!--.xl65{background:#17365D;color:white;font-weight:700;text-align:center;}--></style></head>\
            <body><table><!--StartFragment--><col width=100><col width=90><col width=80>\
            <tr><td colspan=2 class=xl65 x:str>Title</td><td rowspan=2 x:str>Side</td></tr>\
            <tr><td x:str>A</td><td x:str>B</td></tr><!--EndFragment--></table></body></html>";
        let (clean, _) = crate::rte::paste::clean_for_import(excel);
        Editor::new(Doc { blocks: crate::rte::html::import(&clean) })
    }

    #[test]
    fn excel_title_and_side_cell_span_their_grid_slots() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let e = excel_merged_title();
        let sent = crate::rte::html::export(&e.doc);
        assert!(sent.contains("colspan=\"2\"") && sent.contains("rowspan=\"2\""));
        assert_eq!(sent.matches("<td").count(), 4);
        let again = Editor::new(Doc { blocks: crate::rte::html::import(&sent) });
        assert!(crate::rte::html::export(&again.doc) == sent);
    }

    #[test]
    fn clear_format_strips_excel_cell_look_and_keeps_the_table() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let mut e = excel_merged_title();
        assert!(e.doc.blocks.iter().any(|b| b.kind.cell_look().is_some_and(|l| l.bg.is_some())));
        e.select_all();
        e.clear_format();
        assert!(e.doc.blocks.iter().all(|b| b.kind.cell_look().is_none()));
        let sent = crate::rte::html::export(&e.doc);
        assert!(!sent.contains("#17365d") && sent.contains("<table"));
        assert!(e.undo());
        assert!(e.doc.blocks.iter().any(|b| b.kind.cell_look().is_some_and(|l| l.bg.is_some())));
    }


    #[test]
    fn a_tables_lines_are_kept_and_a_one_cell_tables_text_is_only_text() {
        let cell = |table, text: &str| Block::with_text(Kind::cell(table, 0, 0, false), text, Marks::default());
        // two tables in a row, and one first: each gets a line above it
        let mut doc = Doc { blocks: vec![cell(0, "a"), cell(1, "b")] };
        doc.fix();
        let kinds: Vec<_> = doc.blocks.iter().map(|b| (b.kind.table(), b.text())).collect();
        assert_eq!(kinds, [(None, String::new()), (Some(0), "a".into()), (None, String::new()), (Some(1), "b".into()), (None, String::new())]);
        // selecting all of a one-cell table's text and typing replaces the text, not the table
        let mut e = Editor::new(doc);
        e.select(Pos::new(1, 0), Pos::new(1, 1));
        e.insert_text("x");
        assert_eq!(e.doc.blocks[1].text(), "x");
        assert_eq!(e.doc.blocks[1].kind.table(), Some(0));
        // a plain-text paste of lines into a cell stays in it
        e.select(Pos::new(1, 1), Pos::new(1, 1));
        let sel = e.sel;
        e.edit_text(sel, "1\n2", EditKind::Other);
        assert_eq!(e.doc.blocks[1].text(), "x1\n2");
        assert_eq!(e.doc.blocks.iter().filter(|b| b.kind.is_cell()).count(), 2);
    }

    #[test]
    fn styled_table_keeps_widths_and_looks_through_typing_undo_and_row_col_edits() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let (cleaned, _) = crate::rte::paste::clean_for_import(
            "<html><head><style><!--\
            td { border:none; }\
            .h { background:#4472C4; color:white; font-weight:700; border-bottom:1.5pt solid black; }\
            .e { background:#FFF2CC; color:#C00000; font-style:italic; }\
            --></style></head><body><table><!--StartFragment-->\
            <col width=140><col width=70>\
            <tr><td class=h>Item</td><td class=h>Qty</td></tr>\
            <tr><td class=e></td><td>3</td></tr>\
            <!--EndFragment--></table></body></html>"
        );
        let mut e = Editor::new(Doc { blocks: crate::rte::html::import(&cleaned) });
        let first = e.doc.blocks.iter().position(|b| b.kind.is_cell()).unwrap();
        let orig = e.doc.clone();
        // typing into an empty styled cell keeps its look and inherits italic + red
        e.set_caret(Pos::new(first + 2, 0));
        e.insert_text("Apples");
        assert_eq!(e.doc.blocks[first + 2].text(), "Apples");
        assert!(e.doc.blocks[first + 2].runs[0].marks.italic);
        assert_eq!(e.doc.blocks[first + 2].runs[0].marks.color.as_deref(), Some("#c00000"));
        assert_eq!(e.doc.blocks[first + 2].kind.cell_look().and_then(|l| l.bg), Some([0xff, 0xf2, 0xcc]));
        assert_eq!(e.doc.blocks[first + 2].kind.cell_width(), 140);
        assert!(e.undo());
        assert_eq!(e.doc, orig);

        // row/column edits and header toggle preserve widths and looks, and undo restores them
        e.set_caret(Pos::new(first, 0));
        assert!(e.table_op("header"));
        assert_eq!(e.doc.blocks[first].kind.cell_look().and_then(|l| l.bg), Some([0x44, 0x72, 0xc4]));
        assert_eq!(e.doc.blocks[first].kind.cell_width(), 140);
        assert!(e.table_op("row-below"));
        // new row inherits column widths and the body row's borders (not the header's thick bottom border)
        let r = e.doc.table_range(first).unwrap();
        assert_eq!(e.doc.table_dims(&r), (3, 2));
        assert_eq!(e.doc.blocks[first + 2].kind.cell_width(), 140);
        assert_eq!(e.doc.blocks[first + 3].kind.cell_width(), 70);
        assert_eq!(e.doc.blocks[first + 2].kind.cell_look().and_then(|l| l.borders), Some([None; 4]));
        assert_eq!(e.doc.blocks[first + 4].kind.cell_look().and_then(|l| l.bg), Some([0xff, 0xf2, 0xcc]));
        assert!(e.table_op("col-right"));
        let r = e.doc.table_range(first).unwrap();
        assert_eq!(e.doc.table_dims(&r), (3, 3));
        assert_eq!(e.doc.blocks[first + 1].kind.cell_width(), 140);
        assert_eq!(e.doc.blocks[first + 2].kind.cell_width(), 70);
        assert!(e.table_op("del-col"));
        assert!(e.table_op("del-row"));
        assert!(e.undo() && e.undo() && e.undo() && e.undo() && e.undo());
        assert_eq!(e.doc, orig);
    }

    #[test]
    fn structural_edits_rebase_children_and_indent_carries_each_subtree_once() {
        let list = |level, text| {
            let mut block = Block::with_text(Kind::Bullet, text, Marks::default());
            block.indent = level;
            block
        };
        let mut e = Editor::new(Doc { blocks: vec![list(0, "First"), list(0, "Parent"), list(1, "Child"), list(2, "Grandchild")] });
        e.select(Pos::new(1, 0), e.doc.end());
        assert!(e.indent(1));
        assert_eq!(e.doc.blocks.iter().map(|b| b.indent).collect::<Vec<_>>(), [0, 1, 2, 3]);
        assert!(e.indent(-1));
        assert_eq!(e.doc.blocks.iter().map(|b| b.indent).collect::<Vec<_>>(), [0, 0, 1, 2]);
        assert!(e.undo());
        assert_eq!(e.doc.blocks.iter().map(|b| b.indent).collect::<Vec<_>>(), [0, 1, 2, 3]);

        let mut e = Editor::new(Doc { blocks: vec![list(0, ""), list(1, "Child")] });
        e.enter(false);
        assert_eq!((e.doc.blocks[0].kind.clone(), e.doc.blocks[1].indent), (Kind::Para, 0));
        assert!(e.undo());
        e.edit_text(Sel { anchor: Pos::new(0, 0), focus: Pos::new(1, 0) }, "", EditKind::Other);
        assert_eq!(e.doc.blocks[0].indent, 0);
        assert_eq!(e.doc.blocks[0].text(), "Child");
    }

    #[test]
    fn clear_keeps_links_and_caret_movement_discards_unapplied_marks() {
        let mut e = Editor::new(Doc::from_text("Link"));
        e.select_all();
        e.set_link("https://example.test", "");
        e.toggle_mark(Mark::Bold);
        e.clear_format();
        assert_eq!(e.current_link().as_deref(), Some("https://example.test"));
        assert!(!e.current_marks().bold);

        let mut e = Editor::new(Doc::from_text("Word"));
        e.toggle_mark(Mark::Bold);
        e.toggle_mark(Mark::Italic);
        assert!(e.undo()); // There is now a pending mark step on both history stacks.
        e.set_caret(Pos::new(0, 2));
        assert!(!e.can_undo() && !e.can_redo());
        assert!(e.current_marks().is_plain());
        e.toggle_mark(Mark::Bold);
        e.edit_text(e.sel, "a", EditKind::Typing);
        e.set_caret(Pos::new(0, 0));
        assert!(e.undo(), "moving the caret does not discard an actual edit");
        assert_eq!(e.doc.blocks[0].text(), "Word");
    }

    #[test]
    fn projected_plain_edit_does_not_normalize_unrelated_lists() {
        let mut bullet = Block::with_text(Kind::Bullet, "Nested import", Marks::default());
        bullet.indent = 3;
        let mut editor = Editor::new(Doc { blocks: vec![Block::para("Before"), bullet.clone()] });
        editor.replace_suggestion(Pos::new(0, 0), Pos::new(0, 0), "Edit ", false);
        assert_eq!(editor.doc.blocks[0].text(), "Edit Before");
        assert_eq!(editor.doc.blocks[1], bullet);
    }

    #[test]
    fn editor_rejects_unsafe_links_without_altering_content_or_history() {
        let mut e = Editor::new(Doc::from_text("Keep me"));
        e.select_all();
        for url in ["file:///temp/unsafe", "javascript:alert(1)", "tel:+15550100", "custom:target"] {
            e.set_link(url, "changed");
            assert_eq!(e.selected_text(), "Keep me");
            assert!(e.current_link().is_none() && !e.can_undo());
        }
    }

    fn ed(text: &str) -> Editor {
        let mut e = Editor::new(Doc::from_text(text));
        e.set_caret(e.doc.end());
        e
    }
    fn texts(e: &Editor) -> Vec<String> { e.doc.blocks.iter().map(|b| b.text()).collect() }
    fn typ(e: &mut Editor, s: &str) { for c in s.chars() { e.insert_text(&c.to_string()); } }

    #[test]
    fn enter_exits_an_empty_final_code_line_and_shift_enter_keeps_blank_lines() {
        let code = |text| Block::with_text(Kind::Code, text, Marks::default());
        let mut editor = Editor::new(Doc { blocks: vec![code("    first")] });
        editor.set_caret(editor.doc.end());
        editor.enter(false);
        assert_eq!(editor.focus_block().text(), "    first\n    ");
        editor.enter(false);
        assert_eq!(texts(&editor), ["    first", ""]);
        assert_eq!(editor.focus_block().kind, Kind::Para);
        assert_eq!(editor.sel, Sel::caret(Pos::new(1, 0)));
        assert!(editor.undo());
        editor.enter(true);
        editor.enter(true);
        assert_eq!(editor.doc.blocks.len(), 1);
        assert_eq!(editor.focus_block().kind, Kind::Code);
        assert_eq!(editor.focus_block().text(), "    first\n    \n\n");
        editor.enter(false);
        assert_eq!(texts(&editor), ["    first\n    \n", ""]);

        let mut empty = Editor::new(Doc { blocks: vec![code("")] });
        empty.enter(false);
        assert_eq!(empty.doc.blocks, [Block::para("")]);
    }

    #[test]
    fn applying_code_joins_selected_paragraphs_and_keeps_atomic_boundaries_and_selection() {
        let original = Doc { blocks: vec![
            Block::with_text(Kind::Code, "Earlier code", Marks::default()),
            Block::para("écho"), Block::para(""), Block::para("    next"),
            Block::new(Kind::Image(ImageData::default())),
            Block::para("after"), Block::para("    done"), Block::para("Keep"),
        ] };
        let mut editor = Editor::new(original.clone());
        let original_selection = Sel { anchor: Pos::new(7, 0), focus: Pos::new(1, 2) };
        editor.select(original_selection.anchor, original_selection.focus);
        editor.set_block(Kind::Code);
        assert_eq!(texts(&editor), ["Earlier code", "écho\n\n    next", "", "after\n    done", "Keep"]);
        assert!(matches!(editor.doc.blocks[2].kind, Kind::Image(_)));
        assert_eq!(editor.doc.blocks[4].kind, Kind::Para);
        assert_eq!(editor.sel, Sel { anchor: Pos::new(4, 0), focus: Pos::new(1, 2) });
        assert_eq!(crate::rte::html::export(&editor.doc).matches("<pre ").count(), 3);
        assert!(editor.undo());
        assert_eq!(editor.doc, original);
        assert_eq!(editor.sel, original_selection);
        assert!(editor.redo());
        assert_eq!(editor.doc.blocks[1].text(), "écho\n\n    next");

        assert!(editor.undo());
        editor.select(Pos::new(1, 2), Pos::new(3, 4));
        editor.set_block(Kind::Code);
        assert_eq!(editor.sel.focus, Pos::new(1, "écho\n\n    ".len()));
    }

    #[test]
    fn typing_and_undo_groups() {
        let mut e = ed("");
        typ(&mut e, "hello");
        e.enter(false);
        typ(&mut e, "world");
        assert_eq!(texts(&e), vec!["hello", "world"]);
        assert!(e.undo());
        assert_eq!(texts(&e), vec!["hello", ""]);
        assert!(e.undo());
        assert_eq!(texts(&e), vec!["hello"]);
        assert!(e.undo());
        assert_eq!(texts(&e), vec![""]);
        assert!(e.redo());
        assert!(e.redo());
        assert_eq!(texts(&e), vec!["hello", ""]);
    }

    #[test]
    fn markdown_block_rules() {
        let mut e = ed("");
        typ(&mut e, "# Title");
        assert_eq!(e.doc.blocks[0].kind, Kind::Heading(1));
        assert_eq!(texts(&e), vec!["Title"]);
        e.enter(false);
        typ(&mut e, "- a");
        assert_eq!(e.doc.blocks[1].kind, Kind::Bullet);
        e.enter(false);
        assert_eq!(e.doc.blocks[2].kind, Kind::Bullet);
        e.enter(false); // empty item leaves the list
        assert_eq!(e.doc.blocks[2].kind, Kind::Para);
        typ(&mut e, "1. x");
        assert_eq!(e.doc.blocks[2].kind, Kind::Ordered);
        e.undo();
        e.undo();
        assert_eq!(e.doc.blocks[2].kind, Kind::Para);
        assert_eq!(e.doc.blocks[2].text(), "1. ");
    }

    #[test]
    fn markdown_inline_rules() {
        let mut e = ed("");
        typ(&mut e, "a **bold** and *it* `c`");
        let b = &e.doc.blocks[0];
        assert_eq!(b.text(), "a bold and it c");
        assert!(b.runs.iter().any(|r| r.text == "bold" && r.marks.bold));
        assert!(b.runs.iter().any(|r| r.text == "it" && r.marks.italic && !r.marks.bold));
        assert!(b.runs.iter().any(|r| r.text == "c" && r.marks.code));
        assert!(b.runs.iter().any(|r| r.text == " and " && r.marks.is_plain()));
    }

    #[test]
    fn toggle_marks_selection_and_caret() {
        let mut e = ed("hello world");
        e.select(Pos::new(0, 0), Pos::new(0, 5));
        e.toggle_mark(Mark::Bold);
        assert!(e.doc.blocks[0].runs[0].marks.bold);
        assert!(e.current_marks().bold);
        e.toggle_mark(Mark::Bold);
        assert_eq!(e.doc.blocks[0].runs.len(), 1);
        e.set_caret(Pos::new(0, 11));
        e.toggle_mark(Mark::Italic);
        typ(&mut e, "!");
        assert!(e.doc.blocks[0].runs.last().unwrap().marks.italic);
    }

    #[test]
    fn lists_indent_and_backspace() {
        let mut e = ed("");
        typ(&mut e, "- a");
        e.enter(false);
        typ(&mut e, "b");
        assert!(e.indent(1));
        assert_eq!(e.doc.blocks[1].indent, 1);
        e.set_caret(Pos::new(1, 0));
        e.backspace(false);
        assert_eq!(e.doc.blocks[1].indent, 0);
        e.backspace(false);
        assert_eq!(e.doc.blocks[1].kind, Kind::Para);
        e.backspace(false);
        assert_eq!(texts(&e), vec!["ab"]);
    }

    #[test]
    fn links() {
        let mut e = ed("see site");
        e.select(Pos::new(0, 4), Pos::new(0, 8));
        e.set_link("example.com", "");
        assert_eq!(e.doc.blocks[0].runs[1].marks.link.as_deref(), Some("https://example.com"));
        e.set_caret(Pos::new(0, 6));
        assert_eq!(e.current_link().as_deref(), Some("https://example.com"));
        e.set_link("", "");
        assert!(e.doc.blocks[0].runs.iter().all(|r| r.marks.link.is_none()));
    }

    #[test]
    fn tables() {
        let mut e = ed("");
        e.insert_table(2, 2);
        assert_eq!(e.doc.blocks.iter().filter(|b| b.kind.is_cell()).count(), 4);
        typ(&mut e, "a");
        assert!(e.cell_tab(false));
        typ(&mut e, "b");
        e.table_op("col-right");
        assert_eq!(e.doc.blocks.iter().filter(|b| b.kind.is_cell()).count(), 6);
        e.table_op("del-row");
        assert_eq!(e.doc.blocks.iter().filter(|b| b.kind.is_cell()).count(), 3);
        e.table_op("del-table");
        assert!(e.doc.blocks.iter().all(|b| !b.kind.is_cell()));
    }

    #[test]
    fn image_insert_keeps_following_text() {
        let mut e = ed("");
        e.doc.blocks.push(Block::para("On Mon, X wrote:"));
        e.set_caret(Pos::new(0, 0));
        e.insert_image(ImageData { cid: Some("a@b".into()), ..Default::default() });
        typ(&mut e, "hi");
        assert!(matches!(e.doc.blocks[0].kind, Kind::Image(_)));
        assert_eq!(texts(&e)[1..].to_vec(), vec!["hi", "On Mon, X wrote:"]);
        e.set_caret(Pos::new(1, 0));
        e.backspace(false);
        assert!(!e.doc.blocks.iter().any(|b| matches!(b.kind, Kind::Image(_))));
    }

    #[test]
    fn replace_keeps_quote() {
        let mut e = ed("draft");
        e.doc.blocks.push(Block::para("On Mon, X wrote:"));
        e.doc.blocks.push(Block::new(Kind::Quoted { html: "<p>q</p>".into(), text: "q".into(), open: false, cite: true }));
        e.doc.fix();
        e.replace_text("better draft", true);
        assert_eq!(e.doc.blocks[0].text(), "better draft");
        assert!(e.doc.blocks.iter().any(|b| matches!(b.kind, Kind::Quoted { .. })));
        assert!(e.doc.blocks.iter().any(|b| b.text() == "On Mon, X wrote:"));
    }

    #[test]
    fn image_resize_and_replace_range() {
        let mut e = ed("ab");
        e.insert_image(ImageData { src: "https://x.org/a.png".into(), ..Default::default() });
        let b = e.doc.blocks.iter().position(|x| matches!(x.kind, Kind::Image(_))).unwrap();
        assert!(e.resize_image(b, 200, 100, true));
        assert!(e.resize_image(b, 220, 110, false));
        assert!(matches!(&e.doc.blocks[b].kind, Kind::Image(i) if i.width == 220 && i.height == 110));
        e.undo();
        assert!(matches!(&e.doc.blocks[b].kind, Kind::Image(i) if i.width == 0), "one undo step per drag");
        assert!(!e.resize_image(0, 1, 1, true), "not an image");
        let mut e = ed("I wrte this");
        e.replace_range(Pos::new(0, 2), Pos::new(0, 6), "write");
        assert_eq!(texts(&e), vec!["I write this"]);
    }
}
