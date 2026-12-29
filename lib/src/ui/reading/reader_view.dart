import 'dart:async';
import 'dart:io';
import 'package:flutter_rust_bridge/flutter_rust_bridge_for_generated.dart' show Int64List;

import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../format.dart';
import '../../reading_state.dart';
import '../../rust/api/app.dart' as core;
import '../../rust/api/types.dart';
import '../../stow_links.dart';
import 'reading_dialogs.dart';

Future<String?> _toProject(Article a, String text) => addToProject(
      title: a.title,
      from: a.site,
      text: text,
      // The first words lead back to the passage.
      link: stowLink('sitestow://article', {
        'id': '${a.id}',
        if (text != a.excerpt) 'find': text.trim().split(RegExp(r'\s+')).take(8).join(' '),
      }),
    );

/// Highlight colours: yellow, green, blue, pink.
const highlightColors = [Color(0xFFFFE36E), Color(0xFFA8E6A1), Color(0xFF9FD3FF), Color(0xFFFFB3D1)];

class ReaderColors {
  const ReaderColors(this.background, this.text, this.muted, this.accent, this.codeBg);
  final Color background, text, muted, accent, codeBg;

  static ReaderColors of(BuildContext context, int theme) {
    final scheme = Theme.of(context).colorScheme;
    return switch (theme) {
      1 => const ReaderColors(Color(0xFFFFFFFF), Color(0xFF1F1F1F), Color(0xFF6B6B6B), Color(0xFF0B6E57), Color(0xFFF2F2EE)),
      2 => const ReaderColors(Color(0xFFF6EEDC), Color(0xFF3B2F20), Color(0xFF7D6A50), Color(0xFF8A4B12), Color(0xFFECE1C8)),
      3 => const ReaderColors(Color(0xFF161616), Color(0xFFE2E2E2), Color(0xFF9A9A9A), Color(0xFF5FD3B0), Color(0xFF262626)),
      _ => ReaderColors(scheme.surface, scheme.onSurface, scheme.onSurfaceVariant, scheme.primary,
          scheme.surfaceContainerHighest),
    };
  }
}

String blockText(ArticleBlock b) => b.spans.map((s) => s.text).join();

/// Where a selection is in the article: blocks and character offsets.
class TextPlace {
  const TextPlace(this.startBlock, this.startOffset, this.endBlock, this.endOffset);
  final int startBlock, startOffset, endBlock, endOffset;
}

/// Finds selected text in the article, ignoring differences in spaces and line breaks.
class TextLocator {
  TextLocator(List<ArticleBlock> blocks) {
    for (var b = 0; b < blocks.length; b++) {
      final t = blockText(blocks[b]);
      for (var i = 0; i < t.length; i++) {
        final c = t.codeUnitAt(i);
        if (_isSpace(c)) continue;
        _compact.writeCharCode(c);
        _block.add(b);
        _offset.add(i);
      }
    }
    _text = _compact.toString();
  }

  final _compact = StringBuffer();
  late final String _text;
  final _block = <int>[];
  final _offset = <int>[];

  static bool _isSpace(int c) => c == 32 || c == 9 || c == 10 || c == 13 || c == 0xA0 || c == 0x2009 || c == 0x200B;

  TextPlace? find(String selected, {int nearBlock = 0}) {
    final sb = StringBuffer();
    for (final c in selected.codeUnits) {
      if (!_isSpace(c)) sb.writeCharCode(c);
    }
    final needle = sb.toString();
    if (needle.isEmpty) return null;
    // The match nearest the part of the article being read.
    int? best;
    var from = 0;
    while (true) {
      final i = _text.indexOf(needle, from);
      if (i < 0) break;
      if (best == null || (_block[i] - nearBlock).abs() < (_block[best] - nearBlock).abs()) best = i;
      from = i + 1;
    }
    if (best == null) return null;
    final last = best + needle.length - 1;
    return TextPlace(_block[best], _offset[best], _block[last], _offset[last] + 1);
  }
}

class ReaderView extends StatefulWidget {
  const ReaderView({super.key, required this.reading, required this.articleId});

  final ReadingState reading;
  final int articleId;

  @override
  State<ReaderView> createState() => _ReaderViewState();
}

class _ReaderViewState extends State<ReaderView> {
  ArticleContent? _content;
  String? _error;
  TextLocator? _locator;
  final _scroll = ScrollController();
  final _blockKeys = <GlobalKey>[];
  final _recognizers = <GestureRecognizer>[];
  String _selected = '';
  Timer? _saveProgress;
  double _progress = 0;
  bool _speaking = false;
  Timer? _speechPoll;
  bool _showHighlights = false;
  bool _restored = false;

  ReadingState get reading => widget.reading;

  @override
  void initState() {
    super.initState();
    _load();
    reading.changed.addListener(_load);
    _scroll.addListener(_onScroll);
  }

  @override
  void dispose() {
    reading.changed.removeListener(_load);
    _saveProgress?.cancel();
    _speechPoll?.cancel();
    if (_speaking) core.stopSpeaking();
    if (_content != null && _restored) {
      core.setArticleProgress(id: widget.articleId, progress: _progress);
    }
    _scroll.dispose();
    for (final r in _recognizers) {
      r.dispose();
    }
    super.dispose();
  }

  Future<void> _load() async {
    try {
      final c = await core.articleContent(id: widget.articleId);
      if (!mounted) return;
      final first = _content == null;
      setState(() {
        _content = c;
        _error = null;
        _locator = TextLocator(c.blocks);
        while (_blockKeys.length < c.blocks.length) {
          _blockKeys.add(GlobalKey());
        }
      });
      if (first) _restorePosition(c);
    } catch (e) {
      if (mounted) setState(() => _error = '$e');
    }
  }

  /// The block that has the most of the words (all of them, first), or null.
  static int? _blockWithWords(List<ArticleBlock> blocks, String words) {
    final terms = words
        .toLowerCase()
        .split(RegExp(r'[^\p{L}\p{N}]+', unicode: true))
        .where((w) => w.isNotEmpty)
        .toSet();
    if (terms.isEmpty) return null;
    int? best;
    var bestCount = 0;
    for (var i = 0; i < blocks.length; i++) {
      final t = blockText(blocks[i]).toLowerCase();
      final n = terms.where(t.contains).length;
      if (n > bestCount) {
        best = i;
        bestCount = n;
        if (n == terms.length) break;
      }
    }
    return best;
  }

  void _restorePosition(ArticleContent c) {
    final words = reading.jumpToWords;
    final jump = (words == null ? null : _blockWithWords(c.blocks, words)) ?? reading.jumpToBlock;
    reading.jumpToBlock = null;
    reading.jumpToWords = null;
    // Pictures change the length as they load: place twice.
    void place() {
      if (!mounted || !_scroll.hasClients) return;
      if (jump != null && jump < _blockKeys.length) {
        final ctx = _blockKeys[jump].currentContext;
        if (ctx != null) Scrollable.ensureVisible(ctx, alignment: 0.2);
      } else if (c.article.progress > 0.02 && c.article.progress < 0.98) {
        _scroll.jumpTo(_scroll.position.maxScrollExtent * c.article.progress);
      }
    }

    WidgetsBinding.instance.addPostFrameCallback((_) {
      place();
      Future.delayed(const Duration(milliseconds: 450), () {
        place();
        _restored = true;
      });
    });
  }

  void _onScroll() {
    if (!_scroll.hasClients || !_restored) return;
    final max = _scroll.position.maxScrollExtent;
    final p = max <= 0 ? 1.0 : (_scroll.offset / max).clamp(0.0, 1.0);
    if ((p - _progress).abs() > 0.002) setState(() => _progress = p);
    _saveProgress?.cancel();
    _saveProgress = Timer(const Duration(seconds: 1), () {
      core.setArticleProgress(id: widget.articleId, progress: _progress);
    });
  }

  /// The first block at least partly on screen.
  int _firstVisibleBlock() {
    final scrollBox = context.findRenderObject() as RenderBox?;
    if (scrollBox == null) return 0;
    for (var i = 0; i < _blockKeys.length; i++) {
      final box = _blockKeys[i].currentContext?.findRenderObject() as RenderBox?;
      if (box == null || !box.attached) continue;
      final y = box.localToGlobal(Offset.zero, ancestor: scrollBox).dy;
      if (y + box.size.height > 80) return i;
    }
    return 0;
  }

  // -------------------------------------------------------------- actions

  Future<void> _toggleSpeech() async {
    if (_speaking) {
      await core.stopSpeaking();
      _speechPoll?.cancel();
      setState(() => _speaking = false);
      return;
    }
    final from = _scroll.hasClients && _scroll.offset > 40 ? _firstVisibleBlock() : 0;
    try {
      await core.speakArticle(id: widget.articleId, fromBlock: from);
      setState(() => _speaking = true);
      _speechPoll = Timer.periodic(const Duration(seconds: 1), (_) async {
        final on = await core.isSpeaking();
        if (!on && mounted) {
          _speechPoll?.cancel();
          setState(() => _speaking = false);
        }
      });
    } catch (e) {
      _snack('$e');
    }
  }

  void _snack(String text) {
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(text)));
  }

  Future<void> _highlight(int color, {bool withNote = false}) async {
    final c = _content;
    final loc = _locator;
    if (c == null || loc == null || _selected.trim().isEmpty) return;
    final place = loc.find(_selected, nearBlock: _firstVisibleBlock());
    if (place == null) {
      _snack('That selection couldn’t be highlighted. Try selecting text within the article.');
      return;
    }
    var note = '';
    if (withNote) {
      final n = await showNoteDialog(context, quote: _selected.trim());
      if (n == null) return;
      note = n;
    }
    try {
      await core.addHighlight(
        articleId: widget.articleId,
        startBlock: place.startBlock,
        startOffset: place.startOffset,
        endBlock: place.endBlock,
        endOffset: place.endOffset,
        text: _selected.trim(),
        color: color,
        note: note,
      );
      await _load();
      reading.refresh();
    } catch (e) {
      _snack('$e');
    }
  }

  Future<void> _editHighlight(Highlight h) async {
    final result = await showHighlightDialog(context, h);
    if (result == null) return;
    try {
      if (result.delete) {
        await core.deleteHighlight(id: h.id);
      } else {
        await core.updateHighlight(id: h.id, note: result.note, color: result.color);
      }
      await _load();
      reading.refresh();
    } catch (e) {
      _snack('$e');
    }
  }

  void _openLink(String url) {
    core.openUrl(url: url);
    // It opens in the browser as usual; a video can also be kept.
    if (isVideoLink(url) && hasStowApp('Reelstow')) {
      ScaffoldMessenger.of(context).showSnackBar(SnackBar(
        content: const Text('Opened in your browser'),
        persist: false,
        action: SnackBarAction(
            label: 'Download with Reelstow', onPressed: () => _send(getWithReelstow(url))),
      ));
    }
  }

  Future<void> _send(Future<String?> sending) async {
    final messenger = ScaffoldMessenger.of(context);
    final problem = await sending;
    if (problem != null) messenger.showSnackBar(SnackBar(content: Text(problem)));
  }

  // -------------------------------------------------------------- building

  @override
  Widget build(BuildContext context) {
    final prefs = reading.prefs;
    final colors = ReaderColors.of(context, prefs.theme);
    final c = _content;
    return CallbackShortcuts(
      bindings: {
        const SingleActivator(LogicalKeyboardKey.escape): reading.closeReader,
      },
      child: Focus(
        autofocus: true,
        child: ColoredBox(
          color: colors.background,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              _TopBar(
                reading: reading,
                article: c?.article ?? reading.articleById(widget.articleId),
                colors: colors,
                speaking: _speaking,
                onSpeak: c != null && c.blocks.isNotEmpty ? _toggleSpeech : null,
                highlightsOpen: _showHighlights,
                highlightCount: c?.highlights.length ?? 0,
                onHighlights: () => setState(() => _showHighlights = !_showHighlights),
                onChanged: _load,
              ),
              LinearProgressIndicator(
                value: c == null ? null : _progress,
                minHeight: 2,
                backgroundColor: Colors.transparent,
                color: colors.accent.withValues(alpha: 0.7),
              ),
              Expanded(
                child: Row(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Expanded(child: _body(context, colors)),
                    if (_showHighlights && c != null)
                      SizedBox(
                        width: 300,
                        child: _HighlightsPanel(
                          content: c,
                          colors: colors,
                          onTap: (h) {
                            final ctx = h.startBlock < _blockKeys.length ? _blockKeys[h.startBlock].currentContext : null;
                            if (ctx != null) Scrollable.ensureVisible(ctx, alignment: 0.2, duration: const Duration(milliseconds: 300));
                          },
                          onEdit: _editHighlight,
                        ),
                      ),
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }

  Widget _body(BuildContext context, ReaderColors colors) {
    final c = _content;
    if (_error != null) {
      return _Message(colors: colors, icon: Icons.error_outline, title: 'Couldn’t open this article', text: _error!);
    }
    if (c == null) return const Center(child: CircularProgressIndicator());
    final a = c.article;
    if (a.state == ArticleState.saving) {
      return _Message(
        colors: colors,
        icon: Icons.downloading,
        title: 'Saving…',
        text: 'Sitestow is fetching this article and its pictures. It opens here when it’s ready.',
        busy: true,
      );
    }
    if (a.state == ArticleState.failed) {
      return _Message(
        colors: colors,
        icon: Icons.cloud_off,
        title: 'Couldn’t save this article',
        text: a.message,
        actions: [
          FilledButton.icon(onPressed: () => reading.resave(a), icon: const Icon(Icons.refresh), label: const Text('Try again')),
          OutlinedButton.icon(
            onPressed: () => reading.resave(a, browser: true),
            icon: const Icon(Icons.web),
            label: const Text('Try with the browser'),
          ),
          TextButton(onPressed: () => _openLink(a.url), child: const Text('Open the original')),
        ],
      );
    }
    if (a.filePath != null) {
      return _Message(
        colors: colors,
        icon: Icons.picture_as_pdf_outlined,
        title: a.title,
        text: a.message,
        actions: [
          FilledButton.icon(
            onPressed: () => core.openPath(path: a.filePath!),
            icon: const Icon(Icons.open_in_new),
            label: const Text('Open it'),
          ),
          TextButton(onPressed: () => core.revealPath(path: a.filePath!), child: const Text('Show in folder')),
        ],
      );
    }
    for (final r in _recognizers) {
      r.dispose();
    }
    _recognizers.clear();

    final prefs = reading.prefs;
    final family = prefs.serif ? 'Georgia' : 'Segoe UI';
    final base = TextStyle(
      fontFamily: family,
      fontSize: prefs.fontSize,
      height: prefs.lineHeight,
      color: colors.text,
    );
    final hasEarlyImage = c.blocks.take(4).any((b) => b.kind == BlockKind.image);
    final meta = [
      if (a.site.isNotEmpty) a.site,
      if (a.byline != null && a.byline!.isNotEmpty) a.byline!,
      if (a.minutes > 0) '${a.minutes} min read',
    ].join('  ·  ');

    final children = <Widget>[
      Text(a.title,
          style: base.copyWith(fontSize: prefs.fontSize * 1.75, height: 1.2, fontWeight: FontWeight.w700)),
      const SizedBox(height: 10),
      Text.rich(
        TextSpan(children: [
          TextSpan(text: meta),
          if (meta.isNotEmpty) const TextSpan(text: '  ·  '),
          TextSpan(
            text: 'Original',
            style: TextStyle(color: colors.accent, decoration: TextDecoration.underline),
            recognizer: _tap(() => _openLink(a.url)),
          ),
        ]),
        style: TextStyle(fontFamily: 'Segoe UI', fontSize: 13.5, color: colors.muted, height: 1.4),
      ),
      if (a.message.isNotEmpty) ...[
        const SizedBox(height: 14),
        Container(
          padding: const EdgeInsets.all(12),
          decoration: BoxDecoration(color: colors.codeBg, borderRadius: BorderRadius.circular(10)),
          child: Text(a.message, style: TextStyle(color: colors.muted, fontSize: 13.5)),
        ),
      ],
      const SizedBox(height: 26),
      if (a.coverPath != null && !hasEarlyImage && File(a.coverPath!).existsSync()) ...[
        _picture(a.coverPath!, ''),
        const SizedBox(height: 22),
      ],
    ];
    for (var i = 0; i < c.blocks.length; i++) {
      children.add(KeyedSubtree(
        key: _blockKeys[i],
        child: _block(c, i, base, colors),
      ));
    }
    children.addAll([
      const SizedBox(height: 40),
      Divider(color: colors.muted.withValues(alpha: 0.3)),
      const SizedBox(height: 16),
      Wrap(
        spacing: 12,
        runSpacing: 8,
        alignment: WrapAlignment.center,
        children: [
          if (!a.archived)
            FilledButton.icon(
              onPressed: () async {
                await reading.setArchived(a, true);
                reading.closeReader();
              },
              icon: const Icon(Icons.done_all),
              label: const Text('Finished: archive it'),
            ),
          OutlinedButton.icon(
            onPressed: reading.closeReader,
            icon: const Icon(Icons.arrow_back),
            label: const Text('Back to the list'),
          ),
        ],
      ),
      const SizedBox(height: 60),
    ]);

    return SelectionArea(
      onSelectionChanged: (s) => _selected = s?.plainText ?? '',
      contextMenuBuilder: (context, state) {
        final items = <ContextMenuButtonItem>[
          ...state.contextMenuButtonItems,
          if (_selected.trim().isNotEmpty) ...[
            ContextMenuButtonItem(
              label: 'Highlight',
              onPressed: () {
                state.hideToolbar();
                _highlight(0);
              },
            ),
            ContextMenuButtonItem(
              label: 'Highlight with a note',
              onPressed: () {
                state.hideToolbar();
                _highlight(0, withNote: true);
              },
            ),
            if (hasStowApp('Findstow'))
              ContextMenuButtonItem(
                label: 'Find in Findstow',
                onPressed: () {
                  state.hideToolbar();
                  _send(findEverywhere(_selected));
                },
              ),
            if (hasStowApp('Homestow'))
              ContextMenuButtonItem(
                label: 'Add to a project…',
                onPressed: () {
                  state.hideToolbar();
                  final a = _content?.article;
                  if (a != null) _send(_toProject(a, _selected));
                },
              ),
          ],
        ];
        return AdaptiveTextSelectionToolbar.buttonItems(anchors: state.contextMenuAnchors, buttonItems: items);
      },
      child: Scrollbar(
        controller: _scroll,
        child: SingleChildScrollView(
          controller: _scroll,
          padding: const EdgeInsets.symmetric(vertical: 36, horizontal: 28),
          child: Center(
            child: ConstrainedBox(
              constraints: BoxConstraints(maxWidth: prefs.width),
              child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: children),
            ),
          ),
        ),
      ),
    );
  }

  TapGestureRecognizer _tap(VoidCallback f) {
    final r = TapGestureRecognizer()..onTap = f;
    _recognizers.add(r);
    return r;
  }

  Widget _picture(String path, String alt) {
    if (path.startsWith('http')) return const SizedBox.shrink();
    return Center(
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxHeight: 620),
        child: GestureDetector(
          onDoubleTap: () => core.openPath(path: path),
          child: ClipRRect(
            borderRadius: BorderRadius.circular(6),
            child: Image.file(
              File(path),
              semanticLabel: alt.isEmpty ? null : alt,
              fit: BoxFit.contain,
              errorBuilder: (_, _, _) => const SizedBox.shrink(),
            ),
          ),
        ),
      ),
    );
  }

  /// The text of a block as spans, with links, code and highlights.
  List<InlineSpan> _spans(ArticleContent c, int index, TextStyle base, ReaderColors colors) {
    final block = c.blocks[index];
    final text = blockText(block);
    // Highlighted ranges in this block.
    final marks = <(int, int, Highlight)>[];
    for (final h in c.highlights) {
      if (h.startBlock > index || h.endBlock < index) continue;
      final s = h.startBlock == index ? h.startOffset : 0;
      final e = h.endBlock == index ? h.endOffset : text.length;
      if (e > s) marks.add((s.clamp(0, text.length), e.clamp(0, text.length), h));
    }
    final out = <InlineSpan>[];
    var pos = 0;
    for (final run in block.spans) {
      final runStart = pos;
      final runEnd = pos + run.text.length;
      pos = runEnd;
      var style = const TextStyle();
      if (run.bold) style = style.copyWith(fontWeight: FontWeight.w700);
      if (run.italic) style = style.copyWith(fontStyle: FontStyle.italic);
      if (run.code) {
        style = style.copyWith(fontFamily: 'Consolas', fontSize: base.fontSize! * 0.88, backgroundColor: colors.codeBg);
      }
      if (run.link != null) {
        style = style.copyWith(color: colors.accent, decoration: TextDecoration.underline, decorationColor: colors.accent.withValues(alpha: 0.5));
      }
      // Cut the run where highlights start and end.
      final cuts = <int>{runStart, runEnd};
      for (final m in marks) {
        if (m.$1 > runStart && m.$1 < runEnd) cuts.add(m.$1);
        if (m.$2 > runStart && m.$2 < runEnd) cuts.add(m.$2);
      }
      final points = cuts.toList()..sort();
      for (var k = 0; k + 1 < points.length; k++) {
        final a = points[k], b = points[k + 1];
        final piece = text.substring(a, b);
        Highlight? mark;
        for (final m in marks) {
          if (m.$1 <= a && m.$2 >= b) mark = m.$3;
        }
        var st = style;
        GestureRecognizer? rec;
        if (mark != null) {
          final hl = mark;
          st = st.copyWith(
            backgroundColor: highlightColors[hl.color.clamp(0, 3)].withValues(alpha: reading.prefs.theme == 3 ? 0.45 : 0.75),
            color: reading.prefs.theme == 3 ? Colors.white : const Color(0xFF1A1A1A),
          );
          rec = _tap(() => _editHighlight(hl));
        } else if (run.link != null) {
          final link = run.link!;
          rec = _tap(() => _openLink(link));
        }
        out.add(TextSpan(text: piece, style: st, recognizer: rec));
      }
    }
    return out;
  }

  Widget _block(ArticleContent c, int i, TextStyle base, ReaderColors colors) {
    final b = c.blocks[i];
    final gap = base.fontSize! * 0.95;
    Widget rich(TextStyle style) => Text.rich(TextSpan(children: _spans(c, i, style, colors)), style: style);
    switch (b.kind) {
      case BlockKind.heading:
        final scale = switch (b.level) { 2 => 1.4, 3 => 1.22, _ => 1.08 };
        return Padding(
          padding: EdgeInsets.only(top: gap * 0.8, bottom: gap * 0.5),
          child: rich(base.copyWith(fontSize: base.fontSize! * scale, fontWeight: FontWeight.w700, height: 1.3)),
        );
      case BlockKind.quote:
        return Padding(
          padding: EdgeInsets.only(bottom: gap, left: (b.level - 1) * 16.0),
          child: Container(
            padding: const EdgeInsets.only(left: 16),
            decoration: BoxDecoration(border: Border(left: BorderSide(color: colors.muted.withValues(alpha: 0.5), width: 3))),
            child: rich(base.copyWith(color: colors.text.withValues(alpha: 0.85), fontStyle: FontStyle.italic)),
          ),
        );
      case BlockKind.code:
        return Padding(
          padding: EdgeInsets.only(bottom: gap),
          child: Container(
            padding: const EdgeInsets.all(14),
            decoration: BoxDecoration(color: colors.codeBg, borderRadius: BorderRadius.circular(8)),
            child: SingleChildScrollView(
              scrollDirection: Axis.horizontal,
              child: rich(TextStyle(fontFamily: 'Consolas', fontSize: base.fontSize! * 0.8, height: 1.45, color: colors.text)),
            ),
          ),
        );
      case BlockKind.listItem:
        return Padding(
          padding: EdgeInsets.only(bottom: gap * 0.45, left: (b.level - 1).clamp(0, 6) * 24.0),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              SizedBox(
                width: 30,
                child: Text(b.marker, style: base.copyWith(color: colors.muted)),
              ),
              Expanded(child: rich(base)),
            ],
          ),
        );
      case BlockKind.image:
        return Padding(
          padding: EdgeInsets.only(bottom: gap, top: gap * 0.3),
          child: b.image == null ? const SizedBox.shrink() : _picture(b.image!, b.alt),
        );
      case BlockKind.caption:
        return Padding(
          padding: EdgeInsets.only(bottom: gap),
          child: Center(
            child: rich(base.copyWith(fontSize: base.fontSize! * 0.8, color: colors.muted, fontFamily: 'Segoe UI', height: 1.4)),
          ),
        );
      case BlockKind.rule:
        return Padding(
          padding: EdgeInsets.symmetric(vertical: gap * 0.6),
          child: Divider(color: colors.muted.withValues(alpha: 0.35), indent: 80, endIndent: 80),
        );
      case BlockKind.paragraph:
        return Padding(padding: EdgeInsets.only(bottom: gap), child: rich(base));
    }
  }
}

class _Message extends StatelessWidget {
  const _Message({
    required this.colors,
    required this.icon,
    required this.title,
    required this.text,
    this.actions = const [],
    this.busy = false,
  });

  final ReaderColors colors;
  final IconData icon;
  final String title;
  final String text;
  final List<Widget> actions;
  final bool busy;

  @override
  Widget build(BuildContext context) {
    return Center(
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 520),
        child: Padding(
          padding: const EdgeInsets.all(32),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              if (busy) const CircularProgressIndicator() else Icon(icon, size: 52, color: colors.muted),
              const SizedBox(height: 18),
              Text(title,
                  textAlign: TextAlign.center,
                  style: Theme.of(context).textTheme.titleLarge?.copyWith(color: colors.text)),
              const SizedBox(height: 8),
              Text(text, textAlign: TextAlign.center, style: TextStyle(color: colors.muted)),
              if (actions.isNotEmpty) ...[
                const SizedBox(height: 20),
                Wrap(spacing: 10, runSpacing: 10, alignment: WrapAlignment.center, children: actions),
              ],
            ],
          ),
        ),
      ),
    );
  }
}

class _TopBar extends StatelessWidget {
  const _TopBar({
    required this.reading,
    required this.article,
    required this.colors,
    required this.speaking,
    required this.onSpeak,
    required this.highlightsOpen,
    required this.highlightCount,
    required this.onHighlights,
    required this.onChanged,
  });

  final ReadingState reading;
  final Article? article;
  final ReaderColors colors;
  final bool speaking;
  final VoidCallback? onSpeak;
  final bool highlightsOpen;
  final int highlightCount;
  final VoidCallback onHighlights;
  final VoidCallback onChanged;

  @override
  Widget build(BuildContext context) {
    final a = article;
    final iconColor = colors.text.withValues(alpha: 0.8);
    Widget button(String tip, IconData icon, VoidCallback? onPressed, {bool on = false}) => IconButton(
          tooltip: tip,
          onPressed: onPressed,
          color: on ? colors.accent : iconColor,
          icon: Icon(icon),
        );
    return Padding(
      padding: const EdgeInsets.fromLTRB(8, 8, 12, 4),
      child: Row(
        children: [
          button('Back to the list (Esc)', Icons.arrow_back, reading.closeReader),
          const SizedBox(width: 4),
          Expanded(
            child: Text(
              a?.site ?? '',
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: TextStyle(color: colors.muted, fontSize: 13),
            ),
          ),
          if (a != null) ...[
            button(speaking ? 'Stop reading aloud' : 'Read aloud from here', speaking ? Icons.stop_circle_outlined : Icons.record_voice_over_outlined,
                onSpeak, on: speaking),
            button(highlightCount == 0 ? 'Highlights (select text to highlight)' : 'Highlights ($highlightCount)',
                Icons.format_quote_outlined, onHighlights, on: highlightsOpen),
            button(a.favourite ? 'Remove from favourites' : 'Add to favourites', a.favourite ? Icons.star : Icons.star_border,
                () async {
              await reading.setFavourite(a, !a.favourite);
              onChanged();
            }, on: a.favourite),
            button('Tags', Icons.sell_outlined, () async {
              final tags = await showTagsDialog(context, a.tags, reading.allTags);
              if (tags != null) {
                await reading.setTags(a, tags);
                onChanged();
              }
            }),
            button(a.archived ? 'Move back to Unread' : 'Archive (finished)', a.archived ? Icons.unarchive_outlined : Icons.archive_outlined,
                () async {
              await reading.setArchived(a, !a.archived);
              if (!a.archived) {
                reading.closeReader();
              } else {
                onChanged();
              }
            }),
            IconButton(
              tooltip: 'Text and colours',
              color: iconColor,
              icon: const Icon(Icons.text_fields),
              onPressed: () => showReaderPrefs(context, reading),
            ),
            PopupMenuButton<String>(
              tooltip: 'More',
              iconColor: iconColor,
              onSelected: (v) async {
                final messenger = ScaffoldMessenger.of(context);
                try {
                  switch (v) {
                    case 'original':
                      await core.openUrl(url: a.url);
                    case 'browser':
                      await core.openArticleInBrowser(id: a.id);
                    case 'folder':
                      await core.openPath(path: a.folder);
                    case 'copy':
                      await Clipboard.setData(ClipboardData(text: a.url));
                      messenger.showSnackBar(const SnackBar(content: Text('Address copied')));
                    case 'project':
                      final problem = await _toProject(a, a.excerpt);
                      if (problem != null) messenger.showSnackBar(SnackBar(content: Text(problem)));
                    case 'resave':
                      await reading.resave(a);
                    case 'resave-browser':
                      await reading.resave(a, browser: true);
                    case 'epub':
                      final path = await core.exportEpub(ids: Int64List.fromList([a.id]), title: a.title);
                      if (path != null) messenger.showSnackBar(SnackBar(content: Text('Saved $path')));
                    case 'highlights':
                      final path = await core.exportHighlights(articleId: a.id);
                      if (path != null) messenger.showSnackBar(SnackBar(content: Text('Saved $path')));
                    case 'delete':
                      if (context.mounted && await confirmDeleteArticle(context, a)) {
                        await reading.delete(a);
                      }
                  }
                } catch (e) {
                  messenger.showSnackBar(SnackBar(content: Text('$e')));
                }
              },
              itemBuilder: (_) => [
                const PopupMenuItem(value: 'original', child: Text('Open the original')),
                const PopupMenuItem(value: 'browser', child: Text('Open in the web browser')),
                const PopupMenuItem(value: 'folder', child: Text('Show its files')),
                const PopupMenuItem(value: 'copy', child: Text('Copy the address')),
                if (hasStowApp('Homestow'))
                  const PopupMenuItem(value: 'project', child: Text('Add to a project…')),
                const PopupMenuDivider(),
                const PopupMenuItem(value: 'resave', child: Text('Save again')),
                if (core.browserName() != null)
                  PopupMenuItem(value: 'resave-browser', child: Text('Save again with ${core.browserName()}')),
                const PopupMenuDivider(),
                const PopupMenuItem(value: 'epub', child: Text('Save as an e-book (EPUB)…')),
                if (a.highlights > 0 || highlightCount > 0)
                  const PopupMenuItem(value: 'highlights', child: Text('Export highlights (Markdown)…')),
                const PopupMenuDivider(),
                const PopupMenuItem(value: 'delete', child: Text('Delete')),
              ],
            ),
          ],
        ],
      ),
    );
  }
}

class _HighlightsPanel extends StatelessWidget {
  const _HighlightsPanel({required this.content, required this.colors, required this.onTap, required this.onEdit});

  final ArticleContent content;
  final ReaderColors colors;
  final void Function(Highlight) onTap;
  final void Function(Highlight) onEdit;

  @override
  Widget build(BuildContext context) {
    final list = content.highlights;
    return Container(
      decoration: BoxDecoration(
        border: Border(left: BorderSide(color: colors.muted.withValues(alpha: 0.25))),
      ),
      child: list.isEmpty
          ? Padding(
              padding: const EdgeInsets.all(20),
              child: Text(
                'Select text in the article, then right-click and choose Highlight. '
                'Your highlights and notes are listed here.',
                style: TextStyle(color: colors.muted),
              ),
            )
          : ListView.separated(
              padding: const EdgeInsets.all(14),
              itemCount: list.length,
              separatorBuilder: (_, _) => const SizedBox(height: 10),
              itemBuilder: (context, i) {
                final h = list[i];
                return InkWell(
                  borderRadius: BorderRadius.circular(8),
                  onTap: () => onTap(h),
                  onLongPress: () => onEdit(h),
                  child: Container(
                    padding: const EdgeInsets.fromLTRB(12, 8, 4, 8),
                    decoration: BoxDecoration(
                      border: Border(left: BorderSide(color: highlightColors[h.color.clamp(0, 3)], width: 4)),
                    ),
                    child: Row(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Expanded(
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Text(h.text, maxLines: 6, overflow: TextOverflow.ellipsis, style: TextStyle(color: colors.text, height: 1.35)),
                              if (h.note.isNotEmpty) ...[
                                const SizedBox(height: 6),
                                Text(h.note, style: TextStyle(color: colors.accent, fontStyle: FontStyle.italic)),
                              ],
                              const SizedBox(height: 4),
                              Text(formatWhen(h.createdAt), style: TextStyle(color: colors.muted, fontSize: 11.5)),
                            ],
                          ),
                        ),
                        IconButton(
                          tooltip: 'Note, colour or remove',
                          iconSize: 18,
                          color: colors.muted,
                          onPressed: () => onEdit(h),
                          icon: const Icon(Icons.edit_note),
                        ),
                      ],
                    ),
                  ),
                );
              },
            ),
    );
  }
}
