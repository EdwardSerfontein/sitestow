import 'dart:async';

import 'package:flutter/foundation.dart';

import 'rust/api/app.dart' as core;
import 'rust/api/types.dart';

/// What the reading list shows, and its talk with the Rust core.
class ReadingState extends ChangeNotifier {
  ReadingView view = ReadingView.unread;
  String? tag;
  ArticleSort sort = ArticleSort.newest;

  /// The Highlights page is showing instead of a list.
  bool showHighlights = false;

  String query = '';
  List<Article> articles = [];
  bool loaded = false;
  ReadingCounts? counts;

  /// The article open in the reader.
  int? openId;

  /// The block to bring into view when the reader opens (from a highlight).
  int? jumpToBlock;

  /// Words to scroll to when the reader opens (from Findstow); wins over jumpToBlock.
  String? jumpToWords;

  ReaderPrefs prefs = const ReaderPrefs(
      fontSize: 19, serif: true, width: 720, theme: 0, lineHeight: 1.6, speechRate: 0);

  StreamSubscription<ReadingEvent>? _sub;
  Timer? _refreshSoon;
  Timer? _searchDebounce;
  int _seq = 0;

  /// Bumped when an article changes, so an open reader reloads.
  final ValueNotifier<int> changed = ValueNotifier(0);

  Future<void> start() async {
    try {
      await core.readingStart();
      prefs = await core.readerPrefs();
      _sub = core.watchReading().listen(_onEvent);
      await refresh();
    } catch (_) {}
  }

  @override
  void dispose() {
    _sub?.cancel();
    _refreshSoon?.cancel();
    _searchDebounce?.cancel();
    super.dispose();
  }

  void _onEvent(ReadingEvent e) {
    if (e.articleId == openId) changed.value++;
    // Imports send many events: refresh at most twice a second.
    _refreshSoon ??= Timer(const Duration(milliseconds: 500), () {
      _refreshSoon = null;
      refresh();
    });
  }

  Future<void> refresh() async {
    final seq = ++_seq;
    try {
      final list = await core.readingList(view: view, tag: tag, query: query, sort: sort);
      final c = await core.readingCounts();
      if (seq != _seq) return;
      articles = list;
      counts = c;
      loaded = true;
      if (tag != null && !c.tags.any((t) => t.tag.toLowerCase() == tag!.toLowerCase())) {
        tag = null;
      }
      notifyListeners();
    } catch (_) {}
  }

  Article? articleById(int id) {
    for (final a in articles) {
      if (a.id == id) return a;
    }
    return null;
  }

  void setView(ReadingView v) {
    view = v;
    tag = null;
    showHighlights = false;
    openId = null;
    _clearQuery();
    refresh();
  }

  void setTag(String t) {
    tag = t;
    view = ReadingView.all;
    showHighlights = false;
    openId = null;
    _clearQuery();
    refresh();
  }

  void openHighlights() {
    showHighlights = true;
    openId = null;
    _clearQuery();
    notifyListeners();
  }

  void setSort(ArticleSort s) {
    sort = s;
    refresh();
  }

  void _clearQuery() {
    query = '';
    _searchDebounce?.cancel();
  }

  void search(String q) {
    query = q;
    showHighlights = false;
    openId = null;
    _searchDebounce?.cancel();
    notifyListeners();
    _searchDebounce = Timer(const Duration(milliseconds: 220), refresh);
  }

  /// Bumped on every open, so asking for the open article again shows it afresh.
  int openSeq = 0;

  void open(int id, {int? block, String? find}) {
    openSeq++;
    openId = id;
    jumpToBlock = block;
    jumpToWords = find;
    notifyListeners();
  }

  void closeReader() {
    openId = null;
    jumpToBlock = null;
    jumpToWords = null;
    refresh();
  }

  Future<SaveResult> save(String url, List<String> tags) async {
    final r = await core.saveArticle(url: url, tags: tags);
    await refresh();
    return r;
  }

  Future<void> setArchived(Article a, bool archived) async {
    await core.setArticleArchived(id: a.id, archived: archived);
    await refresh();
  }

  Future<void> setFavourite(Article a, bool favourite) async {
    await core.setArticleFavourite(id: a.id, favourite: favourite);
    await refresh();
  }

  Future<void> setTags(Article a, List<String> tags) async {
    await core.setArticleTags(id: a.id, tags: tags);
    await refresh();
  }

  Future<void> delete(Article a) async {
    await core.deleteArticle(id: a.id);
    if (openId == a.id) openId = null;
    await refresh();
  }

  Future<void> resave(Article a, {bool browser = false}) async {
    await core.resaveArticle(id: a.id, useBrowser: browser);
    changed.value++;
    await refresh();
  }

  Future<void> savePrefs(ReaderPrefs p) async {
    prefs = p;
    notifyListeners();
    try {
      await core.saveReaderPrefs(prefs: p);
    } catch (_) {}
  }

  List<String> get allTags => counts?.tags.map((t) => t.tag).toList() ?? const [];

  String get title {
    if (query.trim().isNotEmpty) return 'Search';
    if (tag != null) return '#$tag';
    return switch (view) {
      ReadingView.unread => 'Unread',
      ReadingView.favourites => 'Favourites',
      ReadingView.archive => 'Archive',
      ReadingView.all => 'All articles',
    };
  }
}

extension ReaderPrefsCopy on ReaderPrefs {
  ReaderPrefs copyWith({
    double? fontSize,
    bool? serif,
    double? width,
    int? theme,
    double? lineHeight,
    int? speechRate,
  }) =>
      ReaderPrefs(
        fontSize: fontSize ?? this.fontSize,
        serif: serif ?? this.serif,
        width: width ?? this.width,
        theme: theme ?? this.theme,
        lineHeight: lineHeight ?? this.lineHeight,
        speechRate: speechRate ?? this.speechRate,
      );
}
