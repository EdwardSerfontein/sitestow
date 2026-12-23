import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:local_notifier/local_notifier.dart';
import 'package:windows_taskbar/windows_taskbar.dart';

import 'format.dart';
import 'rust/api/app.dart' as core;
import 'rust/api/types.dart';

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

  Future<void> start() async {
    settings = await core.initCore();
    _sub = core.watchProgress().listen(_onProgress);
    await refresh();
    if (projects.isNotEmpty) select(projects.first.id);
    _setupNotifier();
  }

  @override
  void dispose() {
    _sub?.cancel();
    _detailsTimer?.cancel();
    super.dispose();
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
  void _markStarting(int id) {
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
      message: 'Starting…',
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
