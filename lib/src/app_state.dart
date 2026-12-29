import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:material_ui/material_ui.dart' show ScaffoldMessengerState, SnackBar;
import 'package:local_notifier/local_notifier.dart';
import 'package:windows_taskbar/windows_taskbar.dart';

import 'format.dart';
import 'reading_state.dart';
import 'rust/api/app.dart' as core;
import 'rust/api/types.dart';
import 'stow_links.dart';

bool isBusy(ProjectState s) =>
    s == ProjectState.copying || s == ProjectState.building;

extension CopySettingsCopy on CopySettings {
  CopySettings copyWith({
    ScopeMode? scope,
    bool? includeExternalFiles,
    int? maxDepth,
    int? maxPages,
    int? maxTotalMb,
    int? maxFileMb,
    int? maxMinutes,
    SpeedMode? speed,
    bool? obeyRobots,
    bool? useSitemap,
    bool? browserIdentity,
    List<String>? rules,
    bool? renderScripts,
    bool? keepVersions,
    UpdateSchedule? autoUpdate,
  }) =>
      CopySettings(
        scope: scope ?? this.scope,
        includeExternalFiles: includeExternalFiles ?? this.includeExternalFiles,
        maxDepth: maxDepth ?? this.maxDepth,
        maxPages: maxPages ?? this.maxPages,
        maxTotalMb: maxTotalMb ?? this.maxTotalMb,
        maxFileMb: maxFileMb ?? this.maxFileMb,
        maxMinutes: maxMinutes ?? this.maxMinutes,
        speed: speed ?? this.speed,
        obeyRobots: obeyRobots ?? this.obeyRobots,
        useSitemap: useSitemap ?? this.useSitemap,
        browserIdentity: browserIdentity ?? this.browserIdentity,
        rules: rules ?? this.rules,
        renderScripts: renderScripts ?? this.renderScripts,
        keepVersions: keepVersions ?? this.keepVersions,
        autoUpdate: autoUpdate ?? this.autoUpdate,
      );
}

/// Holds what the UI shows and talks to the Rust core.
class AppState extends ChangeNotifier {
  List<ProjectInfo> projects = [];
  late AppSettings settings;

  /// Live progress of copies started since the app opened.
  final Map<int, CopyProgress> progress = {};

  int? selectedId;
  ProjectDetails? details;
  int? _detailsFor;
  Timer? _detailsTimer;
  StreamSubscription<CopyProgress>? _sub;
  bool _notifierReady = false;
  int _lastTaskbarMode = -1;
  Timer? _scheduleTimer;
  AppLifecycleListener? _lifecycle;

  /// The browser browser mode uses, or null when none is installed.
  String? browser;

  /// A web address found on the clipboard, offered as a new copy.
  String? clipboardOffer;
  String? _lastClipboard;

  /// The reading list (saved articles).
  final ReadingState reading = ReadingState();

  /// The window shows the reading list instead of the website copies.
  bool readingMode = false;

  void setReadingMode(bool on) {
    if (readingMode == on) return;
    readingMode = on;
    searchQuery = '';
    searchResults = null;
    articleResults = null;
    notifyListeners();
  }

  /// Articles found by the same search.
  List<Article>? articleResults;

  /// Searching all copies: the query, and its results once they arrive.
  String searchQuery = '';
  List<SearchHit>? searchResults;
  bool searching = false;
  Timer? _searchDebounce;
  int _searchSeq = 0;

  /// Shows messages from anywhere.
  final messenger = GlobalKey<ScaffoldMessengerState>();

  /// Save an article sent by another Stow app to the reading list.
  Future<void> _saveSent(String url) async {
    setReadingMode(true);
    reading.closeReader();
    String said;
    try {
      final r = await reading.save(url, const []);
      said = r.isNew ? 'Saving $url' : 'You already have this article.';
    } catch (e) {
      said = 'This could not be saved: $e';
    }
    messenger.currentState?.showSnackBar(SnackBar(content: Text(said)));
  }

  /// Act on a `sitestow://article?id=<id>[&block=<n>][&find=<words>]` link (from Findstow)
  /// among a launch's arguments: show that article in the reading list, at that spot.
  /// `sitestow://save?url=<address>` saves an article instead.
  void openLinks(List<String> args) {
    final url = args.map((a) => stowValue(a, 'sitestow://save', 'url')).nonNulls.firstOrNull;
    if (url != null) {
      if (isWebLink(url)) _saveSent(url);
      return;
    }
    for (final a in args) {
      final t = a.trim();
      if (!t.toLowerCase().startsWith('sitestow://')) continue;
      final uri = Uri.tryParse(t);
      final id = int.tryParse(uri?.queryParameters['id'] ?? '');
      if (uri == null || uri.host != 'article' || id == null) continue;
      final find = uri.queryParameters['find'];
      setReadingMode(true);
      reading.open(
        id,
        block: int.tryParse(uri.queryParameters['block'] ?? ''),
        find: find == null || find.trim().isEmpty ? null : find,
      );
      return;
    }
  }

  Future<void> start() async {
    settings = await core.initCore();
    browser = core.browserName();
    await reading.start();
    _sub = core.watchProgress().listen(_onProgress);
    await refresh();
    if (projects.isNotEmpty) select(projects.first.id);
    _setupNotifier();
    // Scheduled updates: soon after starting, then every ten minutes.
    _scheduleTimer = Timer(const Duration(seconds: 30), () {
      _runDueUpdates();
      _scheduleTimer = Timer.periodic(const Duration(minutes: 10), (_) => _runDueUpdates());
    });
    _lifecycle = AppLifecycleListener(onResume: checkClipboard);
    // Whatever is on the clipboard when Sitestow opens was copied before: don't offer it.
    _lastClipboard = (await _readClipboard()) ?? '';
  }

  @override
  void dispose() {
    _sub?.cancel();
    _detailsTimer?.cancel();
    _scheduleTimer?.cancel();
    _searchDebounce?.cancel();
    _lifecycle?.dispose();
    reading.dispose();
    super.dispose();
  }

  Future<void> _runDueUpdates() async {
    try {
      final started = await core.runDueUpdates();
      for (final id in started) {
        _markStarting(id.toInt(), message: 'Scheduled update…');
      }
    } catch (_) {}
  }

  // -------------------------------------------------------------- clipboard

  Future<String?> _readClipboard() async {
    try {
      return (await Clipboard.getData(Clipboard.kTextPlain))?.text?.trim();
    } catch (_) {
      return null;
    }
  }

  /// Offer a web address the user just copied in another program.
  Future<void> checkClipboard() async {
    final text = await _readClipboard();
    if (text == null || text == _lastClipboard) return;
    _lastClipboard = text;
    final uri = Uri.tryParse(text);
    final isWeb = uri != null &&
        (uri.scheme == 'http' || uri.scheme == 'https') &&
        uri.host.contains('.') &&
        !text.contains(RegExp(r'\s')) &&
        uri.host != '127.0.0.1';
    if (!isWeb) return;
    final known = projects.any((p) => p.startUrls.any((u) => u == text || u == '$text/')) ||
        reading.articles.any((a) => a.url == text);
    if (known) return;
    clipboardOffer = text;
    notifyListeners();
  }

  void dismissClipboardOffer() {
    clipboardOffer = null;
    notifyListeners();
  }

  // -------------------------------------------------------------- search

  void search(String query) {
    searchQuery = query;
    _searchDebounce?.cancel();
    if (query.trim().isEmpty) {
      searchResults = null;
      articleResults = null;
      searching = false;
      notifyListeners();
      return;
    }
    searching = true;
    notifyListeners();
    _searchDebounce = Timer(const Duration(milliseconds: 250), () async {
      final seq = ++_searchSeq;
      try {
        final hits = await core.searchCopies(query: query, limit: 200);
        List<Article> articles = const [];
        try {
          articles = await core.readingList(view: ReadingView.all, query: query, sort: ArticleSort.newest);
        } catch (_) {}
        if (seq != _searchSeq) return;
        searchResults = hits;
        articleResults = articles;
      } catch (_) {
        if (seq != _searchSeq) return;
        searchResults = const [];
        articleResults = const [];
      }
      searching = false;
      notifyListeners();
    });
  }

  ProjectInfo? get selected {
    for (final p in projects) {
      if (p.id == selectedId) return p;
    }
    return null;
  }

  /// The project's state, live when it's running.
  ProjectState stateOf(ProjectInfo p) => progress[p.id]?.state ?? p.state;

  bool isRunning(ProjectInfo p) => isBusy(stateOf(p));

  int get runningCount => projects.where(isRunning).length;

  Future<void> refresh() async {
    projects = await core.listProjects();
    if (selectedId != null && selected == null) {
      selectedId = projects.isEmpty ? null : projects.first.id;
    }
    notifyListeners();
  }

  void select(int? id) {
    if (searchQuery.isNotEmpty) {
      searchQuery = '';
      searchResults = null;
      articleResults = null;
    }
    selectedId = id;
    details = null;
    _detailsFor = null;
    notifyListeners();
    if (id != null) loadDetails();
  }

  Future<void> loadDetails() async {
    final id = selectedId;
    if (id == null) return;
    try {
      final d = await core.projectDetails(id: id);
      if (selectedId == id) {
        details = d;
        _detailsFor = id;
        notifyListeners();
      }
    } catch (_) {}
  }

  ProjectDetails? get selectedDetails =>
      _detailsFor == selectedId ? details : null;

  void _onProgress(CopyProgress p) {
    final before = progress[p.projectId]?.state;
    progress[p.projectId] = p;
    final ended = !isBusy(p.state);
    if (ended && before != null && isBusy(before)) {
      refresh().then((_) {
        if (selectedId == p.projectId) loadDetails();
      });
      _notify(p);
    }
    // Keep the Problems/Skipped lists of the open project roughly current while it runs.
    if (!ended && p.projectId == selectedId) {
      _detailsTimer ??= Timer(const Duration(seconds: 4), () {
        _detailsTimer = null;
        loadDetails();
      });
    }
    _updateTaskbar();
    notifyListeners();
  }

  // -------------------------------------------------------------- actions

  Future<ProjectInfo> create({
    required String name,
    required String urls,
    required CopySettings copySettings,
    String? folder,
    bool startNow = true,
  }) async {
    final p = await core.createProject(
        name: name, urls: urls, settings: copySettings, folder: folder);
    await refresh();
    select(p.id);
    if (startNow) await startCopy(p.id);
    return p;
  }

  Future<void> saveProjectSettings(
      int id, String name, CopySettings s) async {
    await core.updateProject(id: id, name: name, settings: s);
    await refresh();
  }

  Future<void> startCopy(int id) async {
    _markStarting(id);
    await core.startCopy(id: id);
  }

  Future<void> updateCopy(int id) async {
    _markStarting(id);
    await core.updateCopy(id: id);
  }

  Future<void> retryFailed(int id) async {
    _markStarting(id);
    await core.retryFailed(id: id);
  }

  Future<void> pause(int id) => core.pauseCopy(id: id);

  /// Show the copy as starting right away, before the first progress report arrives.
  void _markStarting(int id, {String message = 'Starting…'}) {
    final p = projects.where((x) => x.id == id).firstOrNull;
    progress[id] = CopyProgress(
      projectId: id,
      state: ProjectState.copying,
      pages: p?.pages ?? 0,
      files: p?.files ?? 0,
      queued: p?.queued ?? 0,
      failed: p?.failed ?? 0,
      skipped: 0,
      bytes: p?.bytes ?? 0,
      speedBps: 0,
      elapsedSecs: 0,
      active: const [],
      recent: const [],
      message: message,
      buildDone: 0,
      buildTotal: 0,
    );
    notifyListeners();
  }

  Future<void> delete(int id, {required bool deleteFiles}) async {
    await core.deleteProject(id: id, deleteFiles: deleteFiles);
    progress.remove(id);
    if (selectedId == id) selectedId = null;
    await refresh();
    if (selectedId == null && projects.isNotEmpty) select(projects.first.id);
  }

  Future<int> signInFinish(int id) async {
    final n = await core.signInFinish(id: id);
    await refresh();
    return n;
  }

  Future<void> forgetSignIn(int id) async {
    await core.forgetSignIn(id: id);
    await refresh();
  }

  Future<void> saveSettings(AppSettings s) async {
    await core.saveSettings(settings: s);
    settings = s;
    notifyListeners();
  }

  // -------------------------------------------------------------- desktop integration

  Future<void> _setupNotifier() async {
    if (defaultTargetPlatform != TargetPlatform.windows) return;
    try {
      await localNotifier.setup(appName: 'Sitestow');
      _notifierReady = true;
    } catch (_) {}
  }

  void _notify(CopyProgress p) {
    if (!_notifierReady || !settings.notifyOnFinish) return;
    // A pause the user asked for doesn't need a notification.
    if (p.state == ProjectState.stopped && p.message.startsWith('Paused')) return;
    final project = projects.where((x) => x.id == p.projectId).firstOrNull;
    final name = project?.name ?? 'Website copy';
    final title = switch (p.state) {
      ProjectState.complete => 'Copy finished: $name',
      ProjectState.failed => 'Copy failed: $name',
      _ => 'Copy stopped: $name',
    };
    final body = p.state == ProjectState.complete
        ? '${plural(p.pages, 'page')}, ${formatBytes(p.bytes)}. ${p.message}'
        : p.message;
    final n = LocalNotification(title: title, body: body);
    n.onClick = () => select(p.projectId);
    n.show();
  }

  void _updateTaskbar() {
    if (defaultTargetPlatform != TargetPlatform.windows) return;
    try {
      final running = progress.values.where((p) => isBusy(p.state)).toList();
      if (running.isEmpty) {
        if (_lastTaskbarMode != TaskbarProgressMode.noProgress) {
          WindowsTaskbar.setProgressMode(TaskbarProgressMode.noProgress);
          _lastTaskbarMode = TaskbarProgressMode.noProgress;
        }
        return;
      }
      var done = 0, total = 0;
      for (final p in running) {
        done += p.files;
        total += p.files + p.queued;
      }
      if (total == 0) {
        if (_lastTaskbarMode != TaskbarProgressMode.indeterminate) {
          WindowsTaskbar.setProgressMode(TaskbarProgressMode.indeterminate);
          _lastTaskbarMode = TaskbarProgressMode.indeterminate;
        }
        return;
      }
      _lastTaskbarMode = TaskbarProgressMode.normal;
      WindowsTaskbar.setProgress((done * 1000 / total).round(), 1000);
    } catch (_) {}
  }
}
