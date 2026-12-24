// Drives the real app (with the real engine) through the reading list.
// Run with a separate data folder, so your own reading list is never touched:
//   $env:SITESTOW_HOME = "$env:TEMP\sitestow-it"; flutter test integration_test/reading_test.dart -d windows

import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:sitestow/main.dart';
import 'package:sitestow/src/app_state.dart';
import 'package:sitestow/src/rust/api/app.dart' as core;
import 'package:sitestow/src/rust/api/types.dart';
import 'package:sitestow/src/rust/frb_generated.dart';
import 'package:sitestow/src/ui/reading/reader_view.dart';

Future<void> _until(WidgetTester tester, bool Function() done, {int seconds = 60, String what = ''}) async {
  final end = DateTime.now().add(Duration(seconds: seconds));
  while (!done()) {
    if (DateTime.now().isAfter(end)) fail('Timed out waiting for $what');
    await tester.pump(const Duration(milliseconds: 250));
  }
  await tester.pump(const Duration(milliseconds: 300));
}

const _words = 'Gardeners who keep a notebook learn which plants thrive in their soil and which struggle every summer. ';

void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();

  test('finding a selection in the article', () {
    const blocks = [
      ArticleBlock(kind: BlockKind.paragraph, level: 0, marker: '', alt: '', spans: [
        TextRun(text: 'The first ', bold: false, italic: false, code: false),
        TextRun(text: 'paragraph', bold: true, italic: false, code: false),
        TextRun(text: ' ends here.', bold: false, italic: false, code: false),
      ]),
      ArticleBlock(kind: BlockKind.paragraph, level: 0, marker: '', alt: '', spans: [
        TextRun(text: 'Second one starts.', bold: false, italic: false, code: false),
      ]),
    ];
    final loc = TextLocator(blocks);
    final one = loc.find('paragraph ends')!;
    expect([one.startBlock, one.startOffset, one.endBlock, one.endOffset], [0, 10, 0, 24]);
    // Across paragraphs, however the selection joins them.
    final two = loc.find('here.\nSecond')!;
    expect([two.startBlock, two.startOffset, two.endBlock, two.endOffset], [0, 25, 1, 6]);
    expect(loc.find('here.Second'), isNotNull);
    expect(loc.find('nowhere at all'), isNull);
  });

  testWidgets('save, read, highlight, search and archive articles', (tester) async {
    final home = Platform.environment['SITESTOW_HOME'];
    expect(home, isNotNull, reason: 'set SITESTOW_HOME so the test uses its own data folder');

    final png = File('android/app/src/main/res/mipmap-xxhdpi/ic_launcher.png').readAsBytesSync();
    final article = '<html><head><title>Keeping a garden notebook | Garden Weekly</title>'
        '<meta property="og:site_name" content="Garden Weekly"></head><body>'
        '<nav><a href="/">Home</a> <a href="/shop">Shop</a></nav>'
        '<article><h1>Keeping a garden notebook</h1><p class="byline">By Rosa Field</p>'
        '<p>${_words * 6}</p><h2>What to write down</h2>'
        '<ul><li>Sowing dates</li><li>First frost</li></ul>'
        '<figure><img src="/sketch.png" alt="A sketch"><figcaption>A page from the notebook</figcaption></figure>'
        '<p>Tomatoes planted beside basil grew taller in the dry July heat. ${_words * 5}</p></article>'
        '<aside>Buy seeds now</aside></body></html>';
    final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    server.listen((req) {
      if (req.uri.path == '/sketch.png') {
        req.response.headers.contentType = ContentType('image', 'png');
        req.response.add(png);
      } else if (req.uri.path == '/notebook') {
        req.response.headers.contentType = ContentType.html;
        req.response.write(article);
      } else {
        req.response.statusCode = 404;
      }
      req.response.close();
    });
    final base = 'http://127.0.0.1:${server.port}';

    await RustLib.init();
    final state = AppState();
    await state.start();
    // Articles go under the test's own folder.
    await state.saveSettings(AppSettings(
      baseFolder: '$home${Platform.pathSeparator}copies',
      notifyOnFinish: false,
      defaultSpeed: SpeedMode.normal,
      startWithWindows: false,
    ));
    await tester.pumpWidget(SitestowApp(state: state));
    await tester.pump(const Duration(seconds: 1));

    // ---- switch to the reading list: an empty list explains itself
    await tester.tap(find.text('Reading list'));
    await tester.pump(const Duration(seconds: 1));
    expect(find.text('Save articles to read later'), findsOneWidget);

    // ---- save an article through the dialog
    await tester.tap(find.text('Save an article').first);
    await tester.pump(const Duration(milliseconds: 500));
    await tester.enterText(find.widgetWithText(TextField, 'Article address'), '$base/notebook?utm_source=test');
    await tester.enterText(find.widgetWithText(TextField, 'Tags (optional)'), 'garden');
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pump(const Duration(milliseconds: 300));
    await tester.tap(find.widgetWithText(FilledButton, 'Save'));
    await _until(tester, () => state.reading.articles.any((a) => a.state == ArticleState.ready), what: 'the article to be saved');
    final saved = state.reading.articles.single;
    expect(saved.url, '$base/notebook');
    expect(saved.title, 'Keeping a garden notebook');
    expect(saved.site, 'Garden Weekly');
    expect(saved.tags, ['garden']);
    expect(saved.minutes, greaterThan(0));
    expect(saved.coverPath, isNotNull);
    await tester.pump(const Duration(seconds: 1));
    expect(find.text('Keeping a garden notebook'), findsOneWidget);
    expect(find.text('garden'), findsWidgets);

    // ---- open it in the reader: clean text, picture, no clutter
    await tester.tap(find.text('Keeping a garden notebook'));
    await _until(tester, () => find.text('What to write down').evaluate().isNotEmpty, what: 'the reader');
    expect(find.textContaining('Buy seeds'), findsNothing);
    expect(find.text('Sowing dates'), findsOneWidget);
    expect(find.text('A page from the notebook'), findsOneWidget);
    expect(find.byType(Image), findsWidgets);

    // ---- a highlight (as the selection menu makes it) shows in the article and its panel
    final content = await core.articleContent(id: saved.id);
    final i = content.blocks.indexWhere((b) => blockText(b).startsWith('Tomatoes'));
    expect(i, greaterThan(0));
    await core.addHighlight(
      articleId: saved.id, startBlock: i, startOffset: 0, endBlock: i, endOffset: 39,
      text: 'Tomatoes planted beside basil grew taller', color: 1, note: 'try again next year');
    state.reading.changed.value++;
    await tester.pump(const Duration(seconds: 1));
    await tester.tap(find.byTooltip('Highlights (1)'));
    await tester.pump(const Duration(milliseconds: 500));
    expect(find.text('try again next year'), findsOneWidget);

    // ---- text settings change the reader
    await tester.tap(find.byTooltip('Text and colours'));
    await tester.pump(const Duration(milliseconds: 500));
    await tester.tap(find.text('Sepia'));
    await tester.pump(const Duration(milliseconds: 300));
    await tester.tap(find.text('Done'));
    await tester.pump(const Duration(milliseconds: 300));
    expect(state.reading.prefs.theme, 2);
    expect((await core.readerPrefs()).theme, 2);

    // ---- back to the list; the Highlights page lists the highlight
    await tester.tap(find.byTooltip('Back to the list (Esc)'));
    await tester.pump(const Duration(seconds: 1));
    await tester.tap(find.text('Highlights').first);
    await tester.pump(const Duration(seconds: 1));
    expect(find.text('Tomatoes planted beside basil grew taller'), findsOneWidget);

    // ---- search the reading list (the words and the notes)
    await tester.enterText(find.widgetWithText(TextField, 'Search the reading list'), 'basil');
    await _until(tester, () => find.textContaining('mention “basil”').evaluate().isNotEmpty, what: 'the search');
    expect(find.text('Keeping a garden notebook'), findsOneWidget);
    await tester.enterText(find.widgetWithText(TextField, 'Search the reading list'), 'next year');
    await _until(tester, () => state.reading.articles.length == 1 && state.reading.query == 'next year', what: 'note search');
    await tester.enterText(find.widgetWithText(TextField, 'Search the reading list'), '');
    state.reading.search('');
    await tester.pump(const Duration(seconds: 1));

    // ---- archive it: Unread empties, Archive has it
    await tester.tap(find.text('Unread').first);
    await tester.pump(const Duration(seconds: 1));
    await tester.tap(find.byTooltip('Archive').first);
    await _until(tester, () => state.reading.articles.isEmpty, what: 'archiving');
    expect(find.text('All read'), findsOneWidget);
    await tester.tap(find.text('Archive').first);
    await _until(tester, () => state.reading.articles.length == 1, what: 'the archive');

    // ---- the same address again: not a duplicate, back in Unread
    final again = await core.saveArticle(url: '$base/notebook#comments', tags: const []);
    expect(again.isNew, isFalse);
    expect(again.article.archived, isFalse);

    // ---- search everywhere (Websites mode) finds articles too
    await tester.tap(find.text('Websites'));
    await tester.pump(const Duration(milliseconds: 500));
    state.search('tomatoes');
    await _until(tester, () => state.articleResults != null && !state.searching, what: 'search everywhere');
    expect(state.articleResults!.length, 1);
    await tester.pump(const Duration(milliseconds: 500));
    expect(find.textContaining('In your reading list'), findsOneWidget);

    await server.close(force: true);
  });
}
