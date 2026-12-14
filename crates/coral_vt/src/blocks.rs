//! Command blocks: one per prompt, built from shell-integration marks.
//!
//! Each block keeps libghostty tracked references for its prompt, output and
//! end rows, so they stay right while the screen scrolls, history is pruned
//! or the window is resized.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use libghostty_vt::Terminal;
use libghostty_vt::screen::TrackedGridRef;
use libghostty_vt::terminal::{Point, PointCoordinate, PointSpace};

use crate::marks::Mark;

/// Blocks kept per terminal; older ones are forgotten.
const MAX_BLOCKS: usize = 1000;

/// A command and where it sits on screen, for the UI.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockInfo {
    pub id: u64,
    /// The command line as typed (empty while at the prompt).
    pub command: String,
    pub cwd: Option<String>,
    /// Screen row where the prompt starts.
    pub prompt_row: u32,
    /// Screen row where the output starts, once the command ran.
    pub output_row: Option<u32>,
    /// First screen row after the output, once it finished.
    pub end_row: Option<u32>,
    pub exit: Option<i32>,
    pub duration: Option<Duration>,
    /// Start time as Unix seconds.
    pub started_at: Option<u64>,
}

impl BlockInfo {
    /// The command ran and has not finished yet.
    pub fn running(&self) -> bool {
        self.output_row.is_some() && self.end_row.is_none()
    }

    pub fn failed(&self) -> bool {
        self.exit.is_some_and(|c| c != 0)
    }
}

struct Block {
    id: u64,
    command: String,
    cwd: Option<String>,
    prompt: TrackedGridRef,
    output: Option<TrackedGridRef>,
    /// End anchor; the bool says the output ended mid-line.
    end: Option<(TrackedGridRef, bool)>,
    exit: Option<i32>,
    started: Option<Instant>,
    started_at: Option<u64>,
    duration: Option<Duration>,
    finished: bool,
}

#[derive(Default)]
pub struct Blocks {
    list: Vec<Block>,
    next_id: u64,
    pending_command: Option<String>,
    pending_duration: Option<Duration>,
    /// Bumped on every change, so snapshots can reuse the last list.
    pub generation: u64,
    cache: Option<(u64, u64, Arc<Vec<BlockInfo>>)>,
}

fn cursor(term: &Terminal<'_, '_>) -> Option<(Point, bool)> {
    let x = term.cursor_x().ok()?;
    let y = term.cursor_y().ok()?;
    Some((Point::Active(PointCoordinate { x, y: u32::from(y) }), x > 0))
}

fn row_of(r: &TrackedGridRef) -> Option<u32> {
    r.point(PointSpace::Screen).ok().flatten().map(|p| p.y)
}

impl Blocks {
    /// Applies one mark, with the cursor where the mark ended.
    pub fn apply(&mut self, mark: Mark, term: &Terminal<'_, '_>, pwd: Option<String>) {
        self.generation += 1;
        match mark {
            Mark::Meta(key, value) => match key.as_str() {
                "cmd" => self.pending_command = Some(value),
                "dur_ms" => {
                    self.pending_duration = value.parse().ok().map(Duration::from_millis);
                }
                _ => {}
            },
            Mark::PromptStart => {
                let Some((point, _)) = cursor(term) else {
                    return;
                };
                if let Some(last) = self.list.last_mut() {
                    if last.output.is_none() {
                        // Prompt redrawn (empty Enter, ^C, resize): reuse it.
                        if let Ok(r) = term.track_grid_ref(point) {
                            last.prompt = r;
                        }
                        last.cwd = pwd;
                        return;
                    }
                    if !last.finished {
                        // The shell never said it finished (no 133;D).
                        last.finished = true;
                        last.duration = last.started.map(|s| s.elapsed());
                        if let Ok(r) = term.track_grid_ref(point) {
                            last.end = Some((r, false));
                        }
                    }
                }
                let Ok(prompt) = term.track_grid_ref(point) else {
                    return;
                };
                self.next_id += 1;
                self.list.push(Block {
                    id: self.next_id,
                    command: String::new(),
                    cwd: pwd,
                    prompt,
                    output: None,
                    end: None,
                    exit: None,
                    started: None,
                    started_at: None,
                    duration: None,
                    finished: false,
                });
                if self.list.len() > MAX_BLOCKS {
                    self.list.remove(0);
                }
            }
            Mark::InputStart => {}
            Mark::Executed => {
                let Some(last) = self.list.last_mut() else {
                    return;
                };
                if last.output.is_some() {
                    return;
                }
                let Some((point, _)) = cursor(term) else {
                    return;
                };
                last.output = term.track_grid_ref(point).ok();
                last.command = self.pending_command.take().unwrap_or_default();
                last.started = Some(Instant::now());
                last.started_at = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .ok()
                    .map(|d| d.as_secs());
            }
            Mark::Finished(code) => {
                let duration = self.pending_duration.take();
                let Some(last) = self.list.last_mut() else {
                    return;
                };
                if last.output.is_none() || last.finished {
                    return;
                }
                let Some((point, mid_line)) = cursor(term) else {
                    return;
                };
                last.end = term.track_grid_ref(point).ok().map(|r| (r, mid_line));
                last.exit = code;
                last.finished = true;
                last.duration = duration.or_else(|| last.started.map(|s| s.elapsed()));
            }
        }
    }

    /// Where every block is now. `epoch` changes whenever rows may have
    /// moved (new output, resize); the list is reused until then.
    pub fn infos(&mut self, epoch: u64) -> Arc<Vec<BlockInfo>> {
        if let Some((generation, e, list)) = &self.cache
            && *generation == self.generation
            && *e == epoch
        {
            return list.clone();
        }
        // Blocks whose prompt fell out of history are gone for good.
        self.list.retain(|b| b.prompt.has_value());
        let list: Vec<BlockInfo> = self
            .list
            .iter()
            .filter_map(|b| {
                let prompt_row = row_of(&b.prompt)?;
                let end_row = b
                    .end
                    .as_ref()
                    .and_then(|(r, mid)| row_of(r).map(|y| y + u32::from(*mid)));
                Some(BlockInfo {
                    id: b.id,
                    command: b.command.clone(),
                    cwd: b.cwd.clone(),
                    prompt_row,
                    output_row: b.output.as_ref().and_then(row_of),
                    end_row,
                    exit: b.exit,
                    duration: b.duration,
                    started_at: b.started_at,
                })
            })
            .collect();
        let list = Arc::new(list);
        self.cache = Some((self.generation, epoch, list.clone()));
        list
    }

    /// The screen was wiped (`clear`, Ctrl+L): earlier blocks have no rows
    /// left, so they go. A command still running keeps going from the top.
    pub fn screen_cleared(&mut self, term: &Terminal<'_, '_>) {
        let running = self
            .list
            .pop()
            .filter(|b| b.output.is_some() && !b.finished);
        self.list.clear();
        if let Some(mut b) = running
            && let Some((point, _)) = cursor(term)
            && let Ok(r) = term.track_grid_ref(point)
        {
            b.prompt = r;
            b.output = term.track_grid_ref(point).ok();
            self.list.push(b);
        }
        self.generation += 1;
    }

    pub fn clear(&mut self) {
        self.list.clear();
        self.generation += 1;
    }
}
