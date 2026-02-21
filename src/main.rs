mod marketplace;

use chrono::{DateTime, Local};
use crossbeam_channel::{Receiver, Sender};
use eframe::{egui, App, Frame, NativeOptions};
use marketplace::{fetch_keyword_listings, Listing};
use reqwest::blocking::Client;
use std::collections::{HashSet, VecDeque};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

const DEFAULT_USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

fn main() -> eframe::Result<()> {
    let native_options = NativeOptions::default();
    eframe::run_native(
        "Facebook Marketplace Monitor",
        native_options,
        Box::new(|_cc| Box::new(MarketplaceMonitorApp::new())),
    )
}

#[derive(Clone, Debug)]
struct MonitorConfig {
    keywords: Vec<String>,
    interval_minutes: u64,
    cookie_header: String,
    user_agent: String,
    notify_on_first_scan: bool,
}

#[derive(Debug)]
enum WorkerCommand {
    Start(MonitorConfig),
    Stop,
    ScanNow,
    Shutdown,
}

#[derive(Debug)]
enum WorkerEvent {
    Status(String),
    ScanFinished {
        listings: Vec<Listing>,
        new_listings: usize,
        scanned_at: DateTime<Local>,
        errors: Vec<String>,
    },
}

struct WorkerState {
    config: MonitorConfig,
    seen_listing_keys: HashSet<String>,
    initialized: bool,
    next_scan_at: Instant,
}

struct MarketplaceMonitorApp {
    keywords_input: String,
    interval_minutes: u64,
    cookie_input: String,
    user_agent_input: String,
    notify_on_first_scan: bool,
    running: bool,
    last_scan_at: Option<DateTime<Local>>,
    listings: Vec<Listing>,
    event_rx: Receiver<WorkerEvent>,
    command_tx: Sender<WorkerCommand>,
    status_log: VecDeque<String>,
}

impl MarketplaceMonitorApp {
    fn new() -> Self {
        let (command_tx, command_rx) = crossbeam_channel::unbounded();
        let (event_tx, event_rx) = crossbeam_channel::unbounded();
        spawn_worker(command_rx, event_tx);

        Self {
            keywords_input: "bike, desk".to_owned(),
            interval_minutes: 15,
            cookie_input: String::new(),
            user_agent_input: DEFAULT_USER_AGENT.to_owned(),
            notify_on_first_scan: false,
            running: false,
            last_scan_at: None,
            listings: Vec::new(),
            event_rx,
            command_tx,
            status_log: VecDeque::from(vec![
                "Ready. Add keywords and click Start monitoring.".to_owned()
            ]),
        }
    }

    fn push_status(&mut self, message: impl Into<String>) {
        let timestamp = Local::now().format("%H:%M:%S");
        self.status_log
            .push_front(format!("[{timestamp}] {}", message.into()));
        while self.status_log.len() > 14 {
            self.status_log.pop_back();
        }
    }

    fn parse_keywords(&self) -> Vec<String> {
        self.keywords_input
            .split(|ch| ch == ',' || ch == ';' || ch == '\n')
            .map(str::trim)
            .filter(|keyword| !keyword.is_empty())
            .map(ToOwned::to_owned)
            .collect()
    }

    fn start_monitoring(&mut self) {
        let keywords = self.parse_keywords();
        if keywords.is_empty() {
            self.push_status("Add at least one keyword before starting.");
            return;
        }
        if self.interval_minutes == 0 {
            self.push_status("Interval must be at least 1 minute.");
            return;
        }

        let config = MonitorConfig {
            keywords: keywords.clone(),
            interval_minutes: self.interval_minutes,
            cookie_header: self.cookie_input.trim().to_owned(),
            user_agent: if self.user_agent_input.trim().is_empty() {
                DEFAULT_USER_AGENT.to_owned()
            } else {
                self.user_agent_input.trim().to_owned()
            },
            notify_on_first_scan: self.notify_on_first_scan,
        };

        if let Err(err) = self.command_tx.send(WorkerCommand::Start(config)) {
            self.push_status(format!("Failed to start worker: {err}"));
            return;
        }

        self.running = true;
        self.push_status(format!(
            "Monitoring {} keyword(s) every {} minute(s).",
            keywords.len(),
            self.interval_minutes
        ));
    }

    fn stop_monitoring(&mut self) {
        if let Err(err) = self.command_tx.send(WorkerCommand::Stop) {
            self.push_status(format!("Failed to stop worker: {err}"));
            return;
        }
        self.running = false;
        self.push_status("Monitoring paused.");
    }

    fn scan_now(&mut self) {
        if let Err(err) = self.command_tx.send(WorkerCommand::ScanNow) {
            self.push_status(format!("Failed to request scan: {err}"));
        }
    }

    fn handle_worker_events(&mut self) {
        while let Ok(event) = self.event_rx.try_recv() {
            match event {
                WorkerEvent::Status(message) => self.push_status(message),
                WorkerEvent::ScanFinished {
                    listings,
                    new_listings,
                    scanned_at,
                    errors,
                } => {
                    self.last_scan_at = Some(scanned_at);
                    self.listings = listings;
                    if errors.is_empty() {
                        self.push_status(format!(
                            "Scan finished: {} result(s), {} new listing(s).",
                            self.listings.len(),
                            new_listings
                        ));
                    } else {
                        for error in errors {
                            self.push_status(error);
                        }
                        self.push_status(format!(
                            "Scan finished with errors: {} result(s), {} new listing(s).",
                            self.listings.len(),
                            new_listings
                        ));
                    }
                }
            }
        }
    }
}

impl App for MarketplaceMonitorApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut Frame) {
        self.handle_worker_events();
        ctx.request_repaint_after(Duration::from_millis(600));

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Facebook Marketplace Monitor");
            ui.label("Search one or more keywords, poll on a schedule, and get desktop notifications for new listings.");

            ui.separator();
            ui.label("Keywords (comma/newline separated):");
            ui.add(
                egui::TextEdit::multiline(&mut self.keywords_input)
                    .desired_rows(3)
                    .hint_text("bike, desk, macbook"),
            );

            ui.horizontal(|ui| {
                ui.label("Interval (minutes):");
                ui.add(egui::DragValue::new(&mut self.interval_minutes).clamp_range(1..=720));
                ui.checkbox(&mut self.notify_on_first_scan, "Notify on first successful scan");
            });

            ui.label("Facebook cookie header (optional but usually required):");
            ui.add(
                egui::TextEdit::multiline(&mut self.cookie_input)
                    .desired_rows(2)
                    .hint_text("c_user=...; xs=...;"),
            );
            ui.small(
                "If Facebook redirects to login/home, copy your session cookies from your browser and paste them here.",
            );

            ui.label("User agent:");
            ui.add(egui::TextEdit::singleline(&mut self.user_agent_input));

            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!self.running, egui::Button::new("Start monitoring"))
                    .clicked()
                {
                    self.start_monitoring();
                }
                if ui
                    .add_enabled(self.running, egui::Button::new("Stop"))
                    .clicked()
                {
                    self.stop_monitoring();
                }
                if ui
                    .add_enabled(self.running, egui::Button::new("Scan now"))
                    .clicked()
                {
                    self.scan_now();
                }
            });

            ui.separator();
            if let Some(last_scan) = self.last_scan_at {
                ui.label(format!(
                    "Last scan: {}",
                    last_scan.format("%Y-%m-%d %H:%M:%S")
                ));
            } else {
                ui.label("Last scan: not yet");
            }
            ui.label(format!("Current results: {} listing(s)", self.listings.len()));

            ui.separator();
            ui.strong("Status");
            egui::ScrollArea::vertical()
                .id_source("status_log")
                .max_height(160.0)
                .show(ui, |ui| {
                    for line in &self.status_log {
                        ui.label(line);
                    }
                });

            ui.separator();
            ui.strong("Listings");
            egui::ScrollArea::vertical()
                .id_source("listing_results")
                .max_height(260.0)
                .show(ui, |ui| {
                    if self.listings.is_empty() {
                        ui.label("No listings yet.");
                    } else {
                        for listing in &self.listings {
                            ui.group(|ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(format!("[{}]", listing.keyword));
                                    ui.strong(&listing.title);
                                    ui.label(format!(" | {}", listing.price));
                                });
                                ui.hyperlink_to("Open listing", &listing.url);
                            });
                        }
                    }
                });
        });
    }
}

impl Drop for MarketplaceMonitorApp {
    fn drop(&mut self) {
        let _ = self.command_tx.send(WorkerCommand::Shutdown);
    }
}

fn spawn_worker(command_rx: Receiver<WorkerCommand>, event_tx: Sender<WorkerEvent>) {
    thread::spawn(move || {
        let client = match build_http_client() {
            Ok(client) => client,
            Err(err) => {
                let _ = event_tx.send(WorkerEvent::Status(format!(
                    "Failed to build HTTP client: {err}"
                )));
                return;
            }
        };

        let mut state: Option<WorkerState> = None;

        loop {
            let wait_duration = state.as_ref().map(|active| {
                active
                    .next_scan_at
                    .saturating_duration_since(Instant::now())
            });

            let message = match wait_duration {
                Some(duration) => command_rx.recv_timeout(duration).ok(),
                None => command_rx.recv().ok(),
            };

            if let Some(command) = message {
                match command {
                    WorkerCommand::Start(config) => {
                        let status = format!(
                            "Worker started for {} keyword(s) every {} minute(s).",
                            config.keywords.len(),
                            config.interval_minutes
                        );
                        let _ = event_tx.send(WorkerEvent::Status(status));
                        state = Some(WorkerState {
                            config,
                            seen_listing_keys: HashSet::new(),
                            initialized: false,
                            next_scan_at: Instant::now(),
                        });
                    }
                    WorkerCommand::Stop => {
                        state = None;
                        let _ = event_tx.send(WorkerEvent::Status("Worker stopped.".to_owned()));
                    }
                    WorkerCommand::ScanNow => {
                        if let Some(active) = state.as_mut() {
                            active.next_scan_at = Instant::now();
                            let _ = event_tx
                                .send(WorkerEvent::Status("Manual scan requested.".to_owned()));
                        }
                    }
                    WorkerCommand::Shutdown => break,
                }
                continue;
            }

            if let Some(active) = state.as_mut() {
                run_scan(active, &client, &event_tx);
                active.next_scan_at =
                    Instant::now() + Duration::from_secs(active.config.interval_minutes * 60);
            }
        }
    });
}

fn run_scan(state: &mut WorkerState, client: &Client, event_tx: &Sender<WorkerEvent>) {
    let mut all_results: Vec<Listing> = Vec::new();
    let mut errors = Vec::new();

    let _ = event_tx.send(WorkerEvent::Status("Scanning Marketplace...".to_owned()));
    for keyword in &state.config.keywords {
        match fetch_keyword_listings(
            client,
            keyword,
            &state.config.cookie_header,
            &state.config.user_agent,
        ) {
            Ok(mut listings) => all_results.append(&mut listings),
            Err(err) => errors.push(format!("{keyword}: {err}")),
        }
    }

    all_results.sort_by(|a, b| {
        a.keyword
            .cmp(&b.keyword)
            .then(a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });

    let mut seen_in_scan = HashSet::new();
    all_results.retain(|listing| seen_in_scan.insert(listing.id.clone()));

    let mut new_listings = 0usize;
    if state.initialized || state.config.notify_on_first_scan {
        for listing in &all_results {
            let key = listing.id.to_owned();
            if state.seen_listing_keys.insert(key) {
                new_listings += 1;
                send_notification(listing);
            }
        }
    } else {
        for listing in &all_results {
            state.seen_listing_keys.insert(listing.id.to_owned());
        }
        state.initialized = true;
    }

    state.initialized = true;

    let _ = event_tx.send(WorkerEvent::ScanFinished {
        listings: all_results,
        new_listings,
        scanned_at: Local::now(),
        errors,
    });
}

fn send_notification(listing: &Listing) {
    let body = format!(
        "[{}] {} ({})",
        listing.keyword, listing.title, listing.price
    );
    let _ = Command::new("notify-send")
        .arg("New Facebook Marketplace listing")
        .arg(&body)
        .status();
}

fn build_http_client() -> anyhow::Result<Client> {
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::limited(8))
        .build()?;
    Ok(client)
}
