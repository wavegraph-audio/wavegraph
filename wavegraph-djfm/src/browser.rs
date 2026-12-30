//! Load tracks from an externally powered FAT32 stick onto stopped decks.
//!
//! Panel and MIDI gestures share a small ordered queue. Only the USB task
//! owns filesystem cursors and full UTF-8 paths. The LCD gets a short ASCII
//! snapshot, and the mixer never waits for a sector or copies a filename.

pub(crate) mod analysis;
mod cache;
mod catalog;
#[cfg(target_os = "none")]
pub(crate) mod clock;
mod directory;
#[cfg(any(target_os = "none", test))]
mod drive;
#[cfg(any(target_os = "none", test))]
mod medium;
#[cfg(any(target_os = "none", test))]
pub(crate) mod meter;
mod pdb;
#[cfg(any(target_os = "none", test))]
mod reconnect;
#[cfg(any(target_os = "none", test))]
mod role;
mod snapshot;
#[cfg(target_os = "none")]
pub(crate) mod usb;

/// Maximum sectors in one sequential read. Keep the FLAC warmup and
/// the latency bins in sync with the physical cache.
#[cfg(any(target_os = "none", test))]
pub(crate) const READ_SECTORS: usize = 8;

use crate::controls::Layer;
pub(crate) use catalog::Catalog;
use directory::{List, Path, ROWS};
#[cfg(test)]
use fm1_controls::Scan;
use fm1_controls::buttons::{FunctionButtonId as Id, FunctionButtons};
use fm1_controls::{Button, layers};
use fm1_fat32::{BlockDevice, Error, File, Volume};
use heapless::String;
use wavegraph_controller::Deck;
use wavegraph_media::key::{Key, KeyType};

/// Both SEL and controller LOAD belong to the picker visit that queued them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Load {
    deck: Deck,
    visit: u8,
}

impl Load {
    /// Run only after the file probe, under the same lock as PLAY.
    /// If the performer closed and reopened the picker while USB was
    /// busy, still assign the requested deck but leave the new view alone.
    pub fn apply(self, controls: &mut crate::controls::Controls) -> bool {
        if !controls.load_usb(self.deck.index()) {
            return false;
        }
        if self.visit == controls.browser.visit {
            controls.browser.open = false;
        }
        true
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Command {
    Turn(i8),
    // Keep explicit page jumps separate from continuous encoder turns.
    Page(i8),
    Select,
    Choose(Load),
    Playing(Deck),
    Back,
    Rescan,
    Overflow,
}

impl Command {
    pub fn choose(deck: Deck, visit: u8) -> Self {
        Self::Choose(Load { deck, visit })
    }
}

/// Preview only the selected folder of the current picker visit. The
/// delay starts when the new selection is visible, after foreground I/O.
/// Spending one turn at a time lets the deck scheduler preempt a scan.
#[cfg(any(target_os = "none", test))]
#[derive(Default)]
struct Dwell {
    visit: Option<u8>,
    due: u64,
    turns: u8,
}

#[cfg(any(target_os = "none", test))]
impl Dwell {
    fn restart(&mut self, now: u64) {
        self.due = now.saturating_add(400);
        self.turns = 128;
    }

    fn ready(&self, now: u64) -> bool {
        self.visit.is_some() && self.turns != 0 && now >= self.due
    }

    fn spent(&mut self, more: bool) {
        self.turns = if more {
            self.turns.saturating_sub(1)
        } else {
            0
        };
    }
}

/// One bounded queue for both surfaces. Preserve the order of a turn and a
/// press even when the press arrived while a page read was outstanding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Input {
    pub open: bool,
    closing: bool,
    visit: u8,
    page_key: Option<Button>,
    pages: [bool; 2],
    pub home: u8,
    queue: [Option<Command>; 8],
}

impl Input {
    pub const fn new() -> Self {
        Self {
            open: false,
            closing: false,
            visit: 0,
            page_key: None,
            pages: [false; 2],
            home: 0,
            queue: [None; 8],
        }
    }

    fn wake(&self) {
        #[cfg(target_os = "none")]
        usb::WAKE.signal(());
    }

    pub fn pop(&mut self) -> Option<Command> {
        let first = self.queue[0]?;
        self.queue.rotate_left(1);
        *self.queue.last_mut()? = None;
        Some(first)
    }

    /// Forget turns and presses made before the new root was visible.
    pub fn take(&mut self, discard: bool) -> (bool, Option<Command>) {
        if discard {
            self.queue.fill(None);
            self.page_key = None;
            self.pages = [false; 2];
        }
        (self.open, self.pop())
    }

    fn push(&mut self, action: Command) {
        // A pending page tap belongs to the list under the finger. A
        // folder change, load, or rescan on either surface takes priority.
        if !matches!(action, Command::Turn(_) | Command::Page(_)) {
            self.page_key = None;
        }
        // A rescan invalidates all previous positions. On overflow reject
        // the whole burst so a Load can never follow a silently lost turn.
        if action == Command::Rescan {
            self.pages = [false; 2];
            self.queue.fill(None);
        } else if self.queue[0] == Some(Command::Overflow) {
            return;
        }
        let len = self.queue.iter().flatten().count();
        if let Command::Turn(delta) = action
            && let Some(Some(Command::Turn(last))) = self.queue[..len].last_mut()
            && last.signum() == delta.signum()
            && let Some(sum) = last.checked_add(delta)
        {
            *last = sum;
        } else if let Some(slot) = self.queue.get_mut(len) {
            *slot = Some(action);
        } else {
            self.queue.fill(None);
            self.queue[0] = Some(Command::Overflow);
        }
        self.wake();
    }

    fn toggle(&mut self) {
        self.page_key = None;
        self.pages = [false; 2];
        self.open = !self.open;
        if self.open {
            self.visit = self.visit.wrapping_add(1);
        }
        // A press immediately followed by HOME must still reach this
        // mount even if the USB task is finishing a previous read.
        self.wake();
    }

    pub fn back(&mut self) {
        if self.open {
            self.push(Command::Back);
        }
    }

    pub fn browse(&mut self, ticks: i8) {
        if !self.open {
            self.toggle();
        } else if ticks != 0 {
            self.push(Command::Turn(ticks));
        }
    }

    /// Record protection when the performer presses SEL or LOAD, even if the
    /// transport is stopped before the USB task handles this gesture.
    pub fn pick(&mut self, deck: Deck, playing: bool) {
        // The first press reveals the list. Never load an unseen row.
        if !self.open {
            self.toggle();
        } else if playing {
            self.push(Command::Playing(deck));
        } else {
            self.push(Command::choose(deck, self.visit));
        }
    }

    /// The encoder opens folders. LOAD chooses the destination for a file.
    pub fn select(&mut self) {
        if self.open {
            self.push(Command::Select);
        } else {
            self.toggle();
        }
    }

    /// Holding the HOME press that closed a picker must leave both titles
    /// visible. A separate hold from the decks still shows diagnostics.
    pub fn diagnostics(&mut self, held: bool) -> bool {
        self.closing &= held;
        held && !self.closing
    }

    /// Dismiss the intro or dialog even if no picker needs closing.
    pub fn home(&mut self) {
        self.home = self.home.wrapping_add(1);
        if self.open {
            self.closing = true;
            self.toggle();
        }
    }

    /// Both lamps and taps follow the visible window after LCD scrolling.
    pub(crate) fn pages(&self) -> [bool; 2] {
        if self.open { self.pages } else { [false; 2] }
    }

    /// Ignore a redraw that finished after HOME and a new visit.
    pub(crate) fn show_pages(&mut self, shown: &Self, pages: [bool; 2]) {
        if self.open && shown.open && self.visit == shown.visit {
            self.pages = pages;
        }
    }

    // The router cancels a press when the direction becomes unavailable.
    // A folder change or rescan between sweeps also retires page_key.
    fn page(&mut self, keys: layers::Input<'_, Layer>) {
        use Button::{OctaveDown as Down, OctaveUp as Up};
        let pending = self.page_key.take();
        self.page_key = [Down, Up]
            .into_iter()
            .find(|&key| keys.pressed(key) || (pending == Some(key) && keys.is_down(key)));
        if let Some(key) = pending
            && keys.released(key)
        {
            let rows = i8::try_from(ROWS).expect("one screen fits in a turn");
            self.push(Command::Page(if key == Down {
                rows.saturating_neg()
            } else {
                rows
            }));
        }
    }

    /// Claim SELECT, SEL, OCT, and HOME for the entire transition sweep. All
    /// transport, platter, gain, and FX knob edges continue to the mixer.
    pub fn panel(
        &mut self,
        buttons: &FunctionButtons,
        keys: layers::Input<'_, Layer>,
        delta: i8,
        mix: bool,
        focus: usize,
        playing: bool,
    ) -> bool {
        if buttons[Id::Home].pressed() {
            let was_open = self.open;
            self.home();
            if was_open {
                return true;
            }
        }
        // SELECT moves the crossfader in MIX, then becomes the browser dial.
        // Consume this edge before SEL can also activate the first row.
        // A simultaneous FX + SEL belongs to the effect controls.
        if !self.open && mix && buttons[Id::Sel].pressed() && !buttons[Id::Fx].pressed() {
            self.toggle();
            return true;
        }
        if !self.open {
            return false;
        }
        if buttons[Id::Arp].pressed() {
            self.push(Command::Rescan);
        } else {
            self.browse(delta);
            if buttons[Id::Sel].pressed() {
                self.pick([Deck::A, Deck::B][focus], playing);
            } else {
                self.page(keys);
            }
        }
        true
    }
}

/// Shorten the middle to keep track numbers and mix suffixes visible.
/// Fold each unsupported glyph to one cell, leaving the disk name intact.
pub(crate) fn label<const N: usize>(name: &str) -> String<N> {
    let mut out = String::new();
    let width = N;
    let len = name.chars().count();
    let left = width.saturating_sub(3).div_ceil(2);
    let right = len.saturating_sub(width.saturating_sub(3) / 2);
    for (i, ch) in name.chars().enumerate() {
        if len > width && (left..right).contains(&i) {
            if i == left {
                out.push_str("...").expect("space reserved");
            }
        } else {
            out.push(cell(ch)).expect("bounded by label width");
        }
    }
    out
}

fn cell(ch: char) -> char {
    if ch.is_ascii_graphic() || ch == ' ' {
        ch
    } else {
        '?'
    }
}

/// Single display preference for file rows, details, and both deck rails.
pub(crate) fn key_label(key: Option<Key>) -> &'static str {
    key.map_or("", |k| KeyType::default().label(k))
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Icon {
    #[default]
    Track,
    Folder,
    Drive,
}

// The six visible rows only need their first screen of text. Keep one
// complete line for the cursor, including the longest possible suffix.
const NAME_CELLS: usize = 255;
const TAG_CELLS: usize = " [1000BPM, 12A, FLAC]".len();
type Line = String<{ NAME_CELLS + TAG_CELLS }, u16>;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Item {
    pub title: String<40, u8>,
    pub icon: Icon,
}

/// A snapshot contains no handles into a mount. It can outlive one redraw.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct View {
    /// Start a fresh window on a folder change or an explicit page jump.
    pub location: u32,
    /// The FAT volume label, empty for an unnamed or unreadable drive.
    pub volume: String<11>,
    /// A persistent failure, distinct from waiting, scanning, or retrying.
    pub usb_error: bool,
    pub folder: String<26>,
    pub items: heapless::Vec<Item, ROWS>,
    pub line: Line,
    pub selected: usize,
    pub offset: usize,
    pub more: bool,
    pub bytes: Option<u64>,
    pub detail: String<38>,
    pub loaded: [Option<Visual>; 2],
    pub notice: Option<&'static str>,
    pub offline: Option<(&'static str, &'static str)>,
}

impl View {
    pub(crate) fn pages(&self) -> [bool; 2] {
        if self.offline.is_some() || self.usb_error || self.items.is_empty() {
            [false; 2]
        } else {
            [self.offset != 0, self.more]
        }
    }

    fn push(&mut self, name: &str, icon: Icon, suffix: &str) {
        let mut line: Line = name.chars().take(NAME_CELLS).map(cell).collect();
        line.push_str(suffix).expect("reserved metadata cells");
        let title = line[..line.len().min(40)].try_into().expect("ASCII prefix");
        if self.items.len() == self.selected {
            self.line = line;
        }
        self.items.push(Item { title, icon }).expect("six rows");
    }

    /// Both directory sources supply the same logical track line. Keep
    /// the exact centi-BPM in the transport and round only the label.
    pub(crate) fn push_track(&mut self, name: &str, bpm: u32, key: Option<Key>, format: &str) {
        use core::fmt::Write as _;
        let mut suffix = String::<TAG_CELLS>::new();
        if (1..100_000).contains(&bpm) {
            let rounded = bpm.saturating_add(50) / 100;
            write!(suffix, " [{rounded}BPM").expect("four digits and unit");
        }
        let mut extension: String<4> = format.chars().take(4).map(cell).collect();
        extension.make_ascii_uppercase();
        for field in [key_label(key), extension.as_str()] {
            if !field.is_empty() {
                let sep = if suffix.is_empty() { " [" } else { ", " };
                suffix.push_str(sep).expect("separator");
                suffix.push_str(field).expect("bounded tag");
            }
        }
        if !suffix.is_empty() {
            suffix.push(']').expect("closing bracket");
        }
        self.push(name, Icon::Track, &suffix);
    }

    pub fn message(title: &'static str, hint: &'static str) -> Self {
        Self {
            offline: Some((title, hint)),
            ..Self::default()
        }
    }
}

/// Bounded LCD data. The mixer only receives the source flag.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Visual {
    pub title: String<31>,
    pub bpm: u32,
    pub key: Option<Key>,
    pub overview: heapless::Vec<u8, 400>,
    /// A companion is being checked or contains a validated detail cursor.
    /// Raw files and preview-only exports can show PCM immediately.
    pub expects_detail: bool,
}

impl Visual {
    // The panel and the rail must agree if a tag arrives after analysis.
    pub(crate) fn source_key(&self, estimate: &str) -> Option<Key> {
        self.key.or_else(|| Key::from_label(estimate))
    }
}

struct Source {
    path: Path,
    title: String<31>,
    bpm: u32,
    key: String<12>,
    analysis: Option<analysis::Path>,
}

impl Source {
    // Reduce the full catalog row to the fields needed for LOAD before
    // waiting on USB. The future need not retain both copies of the path.
    fn from_track(track: catalog::Track) -> Option<Self> {
        wavegraph_media::ExportPath::parse(&track.path).ok()?;
        Some(Self {
            path: track.path,
            title: label(&track.title),
            bpm: track.bpm,
            key: track.key,
            analysis: track.analysis,
        })
    }
}

/// Keep the original cursor at byte zero for the future decoder. A
/// separate optional analysis file can supply pixels after assignment.
struct MountedTrack {
    #[cfg(target_os = "none")]
    fingerprint: u64,
    #[cfg(any(target_os = "none", test))]
    cache_id: u32,
    file: File,
    visual: Visual,
    detail: Option<analysis::Detail>,
    // The decoder may be waiting for its first packet when ANLZ finishes.
    // A replacement drops the pending positions along with the old file.
    pending_cues: Option<wavegraph_rbox::cues::HotCues>,
}

pub(crate) struct Browser<'a> {
    location: u32,
    volume: String<11>,
    list: List,
    catalog: &'a mut Catalog,
    loaded: [Option<MountedTrack>; 2],
    notice: Option<&'static str>,
}

impl<'a> Browser<'a> {
    // Build the list in its final home before awaiting the first page.
    // Holding a second copy inside an async constructor takes space from
    // the USB read-ahead buffers throughout the same service task.
    fn new(root: fm1_fat32::Directory, catalog: &'a mut Catalog) -> Self {
        Self {
            location: 0,
            volume: String::new(),
            list: List::root(root),
            catalog,
            loaded: [None, None],
            notice: None,
        }
    }

    async fn initialize<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
    ) -> Result<(), Error<D::Error>> {
        self.catalog.mount(volume).await?;
        self.list.library = self.catalog.available;
        if !self.catalog.active {
            self.list.load(volume, &mut async |_| Ok(())).await?;
        }
        Ok(())
    }

    #[cfg(not(target_os = "none"))]
    pub async fn mount<D: BlockDevice>(
        volume: &mut Volume<D>,
        catalog: &'a mut Catalog,
    ) -> Result<Self, Error<D::Error>> {
        let mut browser = Self::new(volume.open_root(), catalog);
        browser.initialize(volume).await?;
        Ok(browser)
    }

    #[cfg(not(target_os = "none"))]
    pub async fn act<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        command: Command,
        assign: impl FnOnce(Load) -> bool,
    ) -> Result<(), Error<D::Error>> {
        self.act_with(
            volume,
            command,
            &mut (),
            |_, d| assign(d),
            &mut async |_, _, _| Ok(None),
        )
        .await
    }

    // Both operations need exclusive access to the controls. Pass
    // the handle through so no lock spans a directory or audio read.
    // With no candidate, service refills the decks during navigation.
    // With a candidate, it can return a reason to decline the load.
    async fn act_with<D: BlockDevice, C>(
        &mut self,
        volume: &mut Volume<D>,
        command: Command,
        context: &mut C,
        assign: impl FnOnce(&mut C, Load) -> bool,
        service: &mut impl AsyncFnMut(
            &mut C,
            &mut Volume<D>,
            Option<(Deck, File, &mut catalog::Scratch)>,
        ) -> Result<Option<&'static str>, Error<D::Error>>,
    ) -> Result<(), Error<D::Error>> {
        let mut refill = async |v: &mut Volume<D>| service(context, v, None).await.map(|_| ());
        self.notice = None;
        // SEL is also the panel's folder opener. Entering Files or a
        // directory never writes a deck, even if the focus is playing.
        let folder = || {
            if self.catalog.active {
                self.catalog.folder()
            } else {
                self.list
                    .rows
                    .get(self.list.selected())
                    .is_some_and(|row| row.folder)
            }
        };
        let command = if matches!(command, Command::Playing(_)) && folder() {
            Command::Select
        } else {
            command
        };
        // Page taps replace the six rows as a unit. Only an encoder
        // turn should let View::follow slide the window by one row.
        if matches!(command, Command::Back | Command::Page(_))
            || (matches!(command, Command::Select | Command::Choose(_)) && folder())
        {
            self.location = self.location.wrapping_add(1);
        }
        match command {
            Command::Turn(_)
            | Command::Page(_)
            | Command::Back
            | Command::Select
            | Command::Choose(_)
                if self.catalog.active
                    && (matches!(command, Command::Turn(_) | Command::Page(_) | Command::Back)
                        || self.catalog.folder()) =>
            {
                match self.catalog.navigate(volume, command, &mut refill).await {
                    Err(Error::Device(error)) => return Err(Error::Device(error)),
                    Err(_) => {
                        self.catalog.clear();
                        self.notice = Some("Catalog error - open Files");
                    }
                    Ok(()) if !self.catalog.active => self.list.load(volume, &mut refill).await?,
                    Ok(()) => {}
                }
            }
            Command::Turn(n) | Command::Page(n) => self.list.turn(volume, n, &mut refill).await?,
            Command::Back if self.list.path.is_empty() && self.catalog.available => {
                self.catalog.active = true;
            }
            Command::Back => self.list.back(volume, &mut refill).await?,
            Command::Select | Command::Choose(_) if self.catalog.active => {
                if let Command::Choose(load) = command {
                    let Some(source) = Source::from_track(self.catalog.recording(volume).await?)
                    else {
                        self.notice = Some("Invalid recording path");
                        return Ok(());
                    };
                    self.load(volume, load, &source, context, assign, service)
                        .await?;
                }
            }
            Command::Select | Command::Choose(_) => {
                let Some(row) = self.list.rows.get(self.list.selected()) else {
                    return Ok(());
                };
                if row.folder && row.label() == ".." && self.list.path.is_empty() {
                    self.catalog.active = self.catalog.available;
                } else if row.folder {
                    match self.list.enter(volume, &mut refill).await {
                        Err(Error::NameTooLong | Error::InvalidName) => {
                            self.notice = Some("Folder path too long")
                        }
                        result => result?,
                    }
                } else if let Command::Choose(load) = command {
                    if let Some(path) = self.list.file_path() {
                        let source = Source {
                            path,
                            title: label(row.label()),
                            bpm: 0,
                            key: String::new(),
                            analysis: None,
                        };
                        self.load(volume, load, &source, context, assign, service)
                            .await?;
                    } else {
                        self.notice = Some("File path too long");
                    }
                }
            }
            Command::Playing(deck) => {
                self.notice = Some(["A PLAYING", "B PLAYING"][deck.index()]);
            }
            Command::Overflow => self.notice = Some("Input dropped - try again"),
            // The USB owner handles rescans by discarding the entire mount.
            Command::Rescan => {}
        }
        Ok(())
    }

    async fn load<D: BlockDevice, C>(
        &mut self,
        volume: &mut Volume<D>,
        load: Load,
        source: &Source,
        context: &mut C,
        assign: impl FnOnce(&mut C, Load) -> bool,
        service: &mut impl AsyncFnMut(
            &mut C,
            &mut Volume<D>,
            Option<(Deck, File, &mut catalog::Scratch)>,
        ) -> Result<Option<&'static str>, Error<D::Error>>,
    ) -> Result<(), Error<D::Error>> {
        let file = match volume.open_file(&source.path).await {
            Ok(file) => file,
            Err(Error::Device(e)) => return Err(Error::Device(e)),
            Err(_) => {
                self.notice = Some("Track missing - check export");
                return Ok(());
            }
        };
        // An empty or unreadable file never replaces a previous good
        // track. The original cursor stays at byte zero for the decoder.
        let mut probe = file;
        let mut header = [0; 12];
        let count = volume.read_file(&mut probe, &mut header).await?;
        if count == 0 {
            self.notice = Some("Empty file");
            return Ok(());
        }
        if u64::try_from(count).ok() != Some(file.size().min(12)) {
            self.notice = Some("Short read");
            return Ok(());
        }

        let check = Some((load.deck, file, &mut self.catalog.scratch));
        self.notice = match service(context, volume, check).await {
            Err(Error::Device(e)) => return Err(Error::Device(e)),
            Err(_) => Some("Could not read track"),
            Ok(reason) => reason,
        };
        if self.notice.is_some() {
            // Keep the picker, the previous deck, and its cue binding.
            return Ok(());
        }
        if !assign(context, load) {
            self.notice = Some(["A PLAYING", "B PLAYING"][load.deck.index()]);
        } else {
            self.loaded[load.deck.index()] = Some(MountedTrack {
                #[cfg(target_os = "none")]
                fingerprint: crate::hot_cues::fingerprint(&source.path, file.size(), &header),
                #[cfg(any(target_os = "none", test))]
                cache_id: cache::Cache::id(&source.path),
                file,
                visual: Visual {
                    title: source.title.clone(),
                    bpm: source.bpm,
                    key: Key::from_label(&source.key),
                    expects_detail: source.analysis.is_some(),
                    ..Visual::default()
                },
                detail: None,
                pending_cues: None,
            });
            // The USB owner runs analyze before the next command. Preserve
            // the exact path for PPTH validation only until that read.
            if let Some(path) = &source.analysis {
                self.catalog.scratch = catalog::Scratch::Analysis {
                    deck: load.deck.index(),
                    recording: source.path.clone(),
                    companion: Some(path.clone()),
                    tags: analysis::CueBytes::new(),
                };
            }
        }
        Ok(())
    }

    /// Publish the title first. Only read analysis for a newly loaded
    /// track, never for cursor motion, page turns, or rejected loads.
    pub async fn analyze<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        import: bool,
        service: &mut impl AsyncFnMut(&mut Volume<D>) -> Result<(), Error<D::Error>>,
    ) -> Result<bool, Error<D::Error>> {
        let catalog::Scratch::Analysis {
            deck,
            recording,
            companion,
            tags,
        } = &mut self.catalog.scratch
        else {
            return Ok(false);
        };
        let (Some(path), Some(track)) = (companion.take(), &mut self.loaded[*deck]) else {
            return Ok(false);
        };
        let (detail, points) = analysis::read(
            volume,
            path,
            recording,
            &mut track.visual,
            import.then_some(tags),
            service,
        )
        .await?;
        track.detail = detail;
        track.pending_cues = points;
        // The player takes the cursor before the next LCD snapshot.
        track.visual.expects_detail = track.detail.is_some();
        Ok(true)
    }

    pub fn view(&self) -> View {
        let mut view = View {
            location: self.location,
            volume: self.volume.clone(),
            ..View::default()
        };
        if self.catalog.active {
            self.catalog.view(&mut view);
        } else {
            self.files(&mut view);
        }
        view.notice = self.notice;
        for (dest, track) in view.loaded.iter_mut().zip(&self.loaded) {
            if let Some(track) = track {
                debug_assert_eq!(track.file.position(), 0);
                *dest = Some(track.visual.clone());
            }
        }
        view
    }

    fn files(&self, view: &mut View) {
        let list = &self.list;
        view.folder = label(if list.path.is_empty() && self.catalog.available {
            "Files"
        } else if list.path.is_empty() {
            "/"
        } else {
            list.path.as_str()
        });
        view.selected = list.selected();
        view.offset = list.offset();
        view.more = list.has_more();
        for row in &list.rows {
            let name = row.label();
            if row.folder {
                view.push(name, Icon::Folder, "");
            } else {
                let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
                let cache = &self.catalog.cache;
                let id = cache::Cache::row_id(&list.path, name);
                let (bpm, key) = cache.lookup(id, Some(row.size));
                view.push_track(stem, bpm, Key::from_label(key), ext);
            }
        }
        if let Some(row) = list.rows.get(list.selected()).filter(|row| !row.folder) {
            view.bytes = Some(row.size);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Status, controller::Surface, controls::Controls};
    use fm1_controls::Encoder;
    use sdmmc_async::testing::{FileSpec, RamCard, fat32_image};

    #[test]
    fn moving_resets_the_delay_and_idle_work_has_a_hard_bound() {
        let mut dwell = Dwell::default();
        dwell.restart(0);
        assert!(!dwell.ready(900));
        dwell.visit = Some(1);
        dwell.restart(1000);
        assert!(!dwell.ready(1399));
        dwell.restart(1399);
        assert!(!dwell.ready(1798));
        for _ in 0..128 {
            assert!(dwell.ready(1799));
            dwell.spent(true);
        }
        assert!(!dwell.ready(1800));
        dwell.restart(2000);
        assert!(dwell.ready(2400));
        dwell.spent(false);
        assert!(!dwell.ready(2600));
    }

    #[test]
    fn page_taps_clamp_at_both_ends_of_a_short_last_screen() {
        let mut router = crate::controls::PanelRouter::new();
        use Button::{OctaveDown as Down, OctaveUp as Up};
        let files = [
            "A       WAV",
            "B       WAV",
            "C       WAV",
            "D       WAV",
            "E       WAV",
            "F       WAV",
            "G       WAV",
            "H       WAV",
        ]
        .map(|short| FileSpec {
            short,
            name: "",
            long: false,
            data: b"audio",
        });
        embassy_futures::block_on(async {
            let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
                .await
                .expect("mount");
            let mut catalog = Catalog::new();
            let mut browser = Browser::mount(&mut volume, &mut catalog)
                .await
                .expect("files");
            let mut c = Controls::new();
            c.browser.select();
            for (key, offset, row, moved) in [
                (Down, 0, 0, false),
                (Up, 6, 0, true),
                (Up, 6, 0, false),
                (Down, 0, 0, true),
                (Down, 0, 0, false),
            ] {
                let before = browser.view();
                let shown = c.browser;
                c.browser.show_pages(&shown, before.pages());
                let keys = [key.into()];
                c.scan(&mut router, &Scan::from_switches(&[], &keys));
                c.scan(&mut router, &Scan::from_switches(&keys, &[]));
                if moved {
                    let cmd = c.browser.pop().expect("one page");
                    assert!(matches!(cmd, Command::Page(_)));
                    browser
                        .act(&mut volume, cmd, |_| false)
                        .await
                        .expect("page");
                }
                let view = browser.view();
                assert_eq!(view.location != before.location, moved);
                assert_eq!((view.offset, view.selected), (offset, row));
                assert_eq!(c.browser.pop(), None);
            }
        });
    }

    #[test]
    fn two_hands_can_browse_and_play_without_switching_focus() {
        let mut controls = Controls::new();
        controls.apply(|b| b == Button::Sel, |_| false, |_| 0);
        assert!(!controls.buttons()[Id::Seq].available());
        controls.apply(
            |b| matches!(b, Button::Sel | Button::Play),
            |_| false,
            |e| match e {
                Encoder::Select => 3,
                Encoder::Knob3 => -1,
                _ => 0,
            },
        );
        assert!(controls.decks[0].playing);
        assert!(!controls.edited_fx().enabled);
        assert_eq!(controls.decks[1].gain, 68);
        let mut surface = Surface::mix_ultra();
        for p in [[11, 0xb0, 1, 127], [9, 0x92, 13, 127], [9, 0x92, 7, 127]] {
            assert!(surface.apply(&mut controls, Status::default(), p, 1));
        }
        assert_eq!(controls.focus, 0);
        assert!(controls.decks[1].playing);
        for cmd in [
            Command::Turn(3),
            Command::choose(Deck::A, 1),
            Command::Turn(-1),
            Command::choose(Deck::B, 1),
        ] {
            assert_eq!(controls.browser.pop(), Some(cmd));
        }
        controls.apply(|b| b == Button::Home, |_| false, |_| 0);
        assert!(!controls.browser.open);
        controls.apply(|b| b == Button::Fx, |_| false, |_| 0);
        controls.apply(|b| b == Button::Sel, |_| false, |_| 0);
        assert!(controls.edited_fx().enabled);
        assert!(!controls.browser.open);
    }

    #[test]
    fn sel_opens_then_loads_on_the_focused_deck_only() {
        let mut c = Controls::new();
        c.apply(|_| false, |_| false, |e| i8::from(e == Encoder::Presets));
        assert_eq!(c.focus, 1);
        c.apply(|b| b == Button::Sel, |_| false, |_| 0);
        assert!(c.browser.open);
        assert_eq!(c.browser.pop(), None);
        assert!(!c.edited_fx().enabled);
        c.apply(|b| b == Button::Sel, |_| false, |_| 0);
        let Some(Command::Choose(load)) = c.browser.pop() else {
            unreachable!("SEL should queue a load");
        };
        assert!(c.browser.open, "wait for the file probe");
        assert_eq!(c.browser.pop(), None);
        assert!(load.apply(&mut c));
        assert!(!c.browser.open);
        assert!(!c.decks[0].usb && c.decks[1].usb);
        assert_eq!(c.focus, 1);
    }

    #[test]
    fn presets_targets_the_deck_and_select_targets_the_row_in_one_sweep() {
        let mut c = Controls::new();
        let crossfader = c.crossfader;
        c.decks[0].playing = true;
        c.apply(|b| b == Button::Sel, |_| false, |_| 0);
        c.apply(
            |b| b == Button::Sel,
            |_| false,
            |e| match e {
                Encoder::Select => 2,
                Encoder::Presets => 1,
                _ => 0,
            },
        );
        assert_eq!(c.focus, 1);
        // Retarget before the USB task takes the first command. The
        // queued load still belongs to B. A remains protected.
        c.apply(
            |b| b == Button::Sel,
            |_| false,
            |e| -i8::from(e == Encoder::Presets),
        );
        assert_eq!(c.focus, 0);
        assert_eq!(c.crossfader, crossfader);
        assert_eq!(c.browser.pop(), Some(Command::Turn(2)));
        assert_eq!(c.browser.pop(), Some(Command::choose(Deck::B, 1)));
        assert_eq!(c.browser.pop(), Some(Command::Playing(Deck::A)));
        assert_eq!(c.browser.pop(), None);
    }

    #[test]
    fn home_exits_without_a_back_action_and_a_new_hold_shows_diagnostics() {
        let mut controls = Controls::new();
        controls.browser.select();
        let home = |b: fm1_controls::Switch| b == Button::Home.into();
        controls.apply(|b| b == Button::Home, home, |_| 0);
        assert!(!controls.browser.open);
        assert_eq!(controls.browser.pop(), None);
        controls.apply(|_| false, home, |_| 0);
        assert!(!controls.diagnostics);
        controls.apply(|_| false, |_| false, |_| 0);
        controls.apply(|b| b == Button::Home, home, |_| 0);
        assert!(controls.diagnostics);
    }

    #[test]
    fn a_playing_deck_is_protected_and_usb_cannot_start_the_demo() {
        let mut controls = Controls::new();
        let mut surface = Surface::mix_ultra();
        controls.decks[0].playing = true;
        assert!(!controls.load_usb(0));
        assert!(controls.load_usb(1));
        // Loading a USB file unbinds PLAY. The hidden demo transport
        // must never receive a press while the controller lamp is dark.
        assert!(
            !surface.buttons(&controls, &Status::default())[Deck::B]
                .play
                .available()
        );
        assert!(!surface.apply(&mut controls, Status::default(), [9, 0x92, 7, 127], 1));
        assert!(!controls.decks[1].playing);
        controls.focus = 1;
        controls.apply(|b| b == Button::Play, |_| false, |_| 0);
        assert!(!controls.decks[1].playing);
        assert_eq!(controls.decks[1].usb_audio, crate::stream::State::Loading);
        controls.decks[1].usb_audio = crate::stream::State::Ready;
        assert!(
            surface.buttons(&controls, &Status::default())[Deck::B]
                .play
                .available()
        );
        assert!(surface.apply(&mut controls, Status::default(), [9, 0x92, 7, 127], 2));
        assert!(controls.decks[1].playing);
        assert!(!controls.load_usb(1));
        controls.apply(|b| b == Button::Play, |_| false, |_| 0);
        assert!(!controls.decks[1].playing);
        assert_eq!(controls.focus, 0, "A is now the sole playing deck");
        controls.apply(|_| false, |_| false, |e| i8::from(e == Encoder::Presets));
        assert_eq!(controls.focus, 1);
        controls.apply(|b| b == Button::Rec, |_| false, |_| 0);
        assert_eq!(controls.decks[1].usb_audio, crate::stream::State::Seeking);
        assert!(controls.buttons().play().available());
        controls.apply(|b| b == Button::Play, |_| false, |_| 0);
        assert!(controls.decks[1].playing);
        controls.clear_usb();
        assert!(controls.decks[0].playing);
        assert!(!controls.decks[1].usb && !controls.decks[1].playing);
    }

    #[test]
    fn swaps_discard_old_input_and_overflow_never_loads_the_wrong_row() {
        let mut input = Input::new();
        input.pick(Deck::B, false);
        assert_eq!(input.take(false), (true, None));
        input.browse(1);
        input.pick(Deck::A, false);
        assert_eq!(input.take(true), (true, None));
        input.browse(1);
        input.browse(2);
        assert_eq!(input.pop(), Some(Command::Turn(3)));
        for _ in 0..10 {
            input.browse(1);
            input.browse(-1);
        }
        input.pick(Deck::A, false);
        assert_eq!(input.pop(), Some(Command::Overflow));
        assert_eq!(input.pop(), None);
        input.browse(12);
        input.push(Command::Rescan);
        assert_eq!(input.pop(), Some(Command::Rescan));
        assert_eq!(input.pop(), None);
    }

    #[test]
    fn raw_picker_matches_the_full_file_name_and_size_before_showing_hints() {
        let files = [
            FileSpec {
                short: "MIX     WAV",
                name: "",
                long: false,
                data: b"RIFF1234WAVE",
            },
            FileSpec {
                short: "MIX     MP3",
                name: "",
                long: false,
                data: b"ID3",
            },
        ];
        embassy_futures::block_on(async {
            let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
                .await
                .expect("FAT32");
            let mut catalog = Catalog::new();
            let wav = cache::Cache::id("/mix.wav");
            let mp3 = cache::Cache::id("/mix.mp3");
            catalog.cache.remember(wav, 12, 12_800, "Cm");
            catalog.cache.remember(mp3, 99, 13_000, "Am");
            let browser = Browser::mount(&mut volume, &mut catalog)
                .await
                .expect("mount");
            let page = browser.view();
            assert_eq!(page.items[0].title, "MIX [MP3]");
            assert_eq!(page.items[1].title, "MIX [128BPM, 5A, WAV]");
        });
    }

    #[test]
    fn load_checks_the_companion_path_once_for_the_assigned_deck() {
        // Both recordings point to the same DAT. PPTH names only A.WAV,
        // regardless of which deck receives it or what title is displayed.
        let dat = b"PMAI\0\0\0\x0c\0\0\0\x72\
                    PPTH\0\0\0\x10\0\0\0\x1e\0\0\0\x0e\0/\0A\0.\0W\0A\0V\0\0\
                    PWV3\0\0\0\x18\0\0\0\x1c\0\0\0\x01\0\0\0\x04\0\0\0\0\x07\x30\x1e\x0a\
                    PCO2\0\0\0\x14\0\0\0\x2c\0\0\0\x01\0\x01\0\0\
                    PCP2\0\0\0\x10\0\0\0\x18\0\0\0\x08\x01\0\0\0\0\0\x03\xe8";
        let files = [
            ("A       WAV", b"RIFF".as_slice()),
            ("B       WAV", b"RIFF".as_slice()),
            ("ANLZ0000DAT", dat.as_slice()),
        ]
        .map(|(short, data)| FileSpec {
            short,
            name: "",
            long: false,
            data,
        });
        embassy_futures::block_on(async {
            let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
                .await
                .expect("FAT32");
            let mut catalog = Catalog::new();
            let mut browser = Browser::new(volume.open_root(), &mut catalog);
            for (deck, path, valid, import) in [
                (Deck::B, "/A.WAV", true, true),
                (Deck::B, "/A.WAV", true, false),
                (Deck::A, "/B.WAV", false, true),
            ] {
                let source = Source {
                    path: path.try_into().expect("recording"),
                    title: label("Shared title"),
                    bpm: 0,
                    key: String::new(),
                    analysis: Some("/ANLZ0000.DAT".try_into().expect("companion")),
                };
                browser
                    .load(
                        &mut volume,
                        Load { deck, visit: 0 },
                        &source,
                        &mut (),
                        |_, _| true,
                        &mut async |_, _, check| {
                            if let Some((_, _, scratch)) = check {
                                let _ = scratch.trial();
                            }
                            Ok(None)
                        },
                    )
                    .await
                    .expect("load");
                let track = browser.loaded[deck.index()].as_ref().expect("assigned");
                assert!(track.visual.expects_detail);
                assert_eq!(track.pending_cues, None);
                for expected in [true, false] {
                    let changed = browser
                        .analyze(&mut volume, import, &mut async |_| Ok(()))
                        .await
                        .expect("analysis");
                    assert_eq!(changed, expected);
                }
                let track = browser.loaded[deck.index()].as_ref().expect("assigned");
                assert_eq!(track.detail.is_some(), valid);
                assert_eq!(track.visual.expects_detail, valid);
                assert_eq!(track.pending_cues.is_some(), valid && import);
                assert_eq!(
                    track.pending_cues.and_then(|pads| pads[7]),
                    (valid && import).then_some(1000)
                );
            }
        });
    }

    #[test]
    fn both_loads_survive_navigation_but_only_for_one_mount() {
        let files = [
            FileSpec {
                short: "FREQUEN~FLA",
                name: "Fréquence (Acid Warehouse Extended Mix).flac",
                long: true,
                data: b"fLaC",
            },
            FileSpec {
                short: "MIX     WAV",
                name: "",
                long: false,
                data: b"RIFF1234WAVE",
            },
            FileSpec {
                short: "ZERO    MP3",
                name: "",
                long: false,
                data: b"",
            },
        ];
        embassy_futures::block_on(async {
            let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
                .await
                .expect("FAT32");
            let mut catalog = Catalog::new();
            let mut browser = Browser::mount(&mut volume, &mut catalog)
                .await
                .expect("mount");
            for cmd in [
                Command::choose(Deck::A, 0),
                Command::Turn(1),
                Command::choose(Deck::B, 0),
                Command::Turn(1),
                Command::choose(Deck::A, 0),
            ] {
                browser.act(&mut volume, cmd, |_| true).await.expect("read");
            }
            let page = browser.view();
            assert_eq!(page.notice, Some("Empty file"));
            browser
                .act(&mut volume, Command::Turn(-1), |_| true)
                .await
                .expect("return to WAV");
            browser
                .act(&mut volume, Command::choose(Deck::A, 0), |_| false)
                .await
                .expect("PLAY won during file I/O");
            assert_eq!(browser.view().notice, Some("A PLAYING"));
            assert_eq!(browser.view().loaded, page.loaded);
            browser
                .act(&mut volume, Command::Turn(-1), |_| true)
                .await
                .expect("return to FLAC");
            // Refuse the FLAC before the same assignment callback that
            // clears cues and closes the picker for SEL or LOAD.
            let mut assigned = false;
            browser
                .act_with(
                    &mut volume,
                    Command::choose(Deck::A, 0),
                    &mut assigned,
                    |called, _| {
                        *called = true;
                        true
                    },
                    &mut async |_, _, check| {
                        let Some((deck, file, scratch)) = check else {
                            unreachable!("a nonempty FLAC must reach the trial")
                        };
                        assert_eq!(deck, Deck::A);
                        assert_eq!(file.position(), 0);
                        let _ = scratch.trial();
                        Ok(Some("Unsupported track"))
                    },
                )
                .await
                .expect("rejected load");
            assert!(!assigned);
            assert_eq!(browser.view().notice, Some("Unsupported track"));
            assert_eq!(browser.view().loaded, page.loaded);
            let name = &page.loaded[0].as_ref().expect("A").title;
            assert!(name.starts_with("Fr?quence"));
            assert!(name.ends_with("Mix).flac"));
            assert_eq!(page.loaded[1].as_ref().expect("B").title, "MIX.WAV");
            let first = browser.loaded[0].as_ref().expect("A");
            assert_eq!(
                first.cache_id,
                cache::Cache::id(&format!("/{}", files[0].name))
            );
            assert_eq!(first.file.position(), 0);
            let mut file = first.file;
            let mut magic = [0; 4];
            assert_eq!(volume.read_file(&mut file, &mut magic).await, Ok(4));
            assert_eq!(&magic, b"fLaC");
            let other = Browser::mount(&mut volume, &mut catalog)
                .await
                .expect("new session");
            assert!(other.loaded.iter().all(Option::is_none));
        });
    }
}
