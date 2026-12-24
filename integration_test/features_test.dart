// Drives the real app (with the real engine) through the 1.1 features.
// Run with a separate data folder, so your own copies are never touched:
//   $env:SITESTOW_HOME = "$env:TEMP\sitestow-it"; flutter test integration_test -d windows

import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:sitestow/main.dart';
import 'package:sitestow/src/app_state.dart';
import 'package:sitestow/src/rust/api/app.dart' as core;
import 'package:sitestow/src/rust/api/types.dart';
import 'package:sitestow/src/rust/frb_generated.dart';

String _page(String title, String body) =>
    '<html><head><title>$title</title></head><body>$body</body></html>';

Future<void> _until(WidgetTester tester, bool Function() done, {int seconds = 60, String what = ''}) async {
  final end = DateTime.now().add(Duration(seconds: seconds));
  while (!done()) {
    if (DateTime.now().isAfter(end)) fail('Timed out waiting for $what');
    await tester.pump(const Duration(milliseconds: 250));
  }
  await tester.pump(const Duration(milliseconds: 300));
}

void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();

  testWidgets('search, changes, browser mode and settings', (tester) async {
    final home = Platform.environment['SITESTOW_HOME'];
    expect(home, isNotNull, reason: 'set SITESTOW_HOME so the test uses its own data folder');

    // A small site served from this test.
    final pages = <String, String>{
      '/': _page('Garden home', '<p>Welcome.</p><a href="/roses.html">Roses</a> <a href="/tulips.html">Tulips</a>'),
      '/roses.html': _page('Roses', '<p>Roses need six hours of sun and deep watering twice a week.</p>'),
      '/tulips.html': _page('Tulips', '<p>Plant tulip bulbs in autumn, pointy end up.</p>'),
      '/app/': '<html><head><title>Bird app</title></head><body><div id="root"></div>'
          '<script>document.getElementById("root").innerHTML = "<h1>Hummingbird facts</h1><p>A hummingbird heart beats 1200 times a minute.</p>";</script>'
          '</body></html>',
    };
    final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    server.listen((req) {
      final body = pages[req.uri.path];
      req.response.statusCode = body == null ? 404 : 200;
      req.response.headers.contentType = ContentType.html;
      req.response.write(body ?? 'not here');
      req.response.close();
    });
    final base = 'http://127.0.0.1:${server.port}';

    await RustLib.init();
    final state = AppState();
    await state.start();
    await tester.pumpWidget(SitestowApp(state: state));
    await tester.pump(const Duration(seconds: 1));

    final folder = '$home${Platform.pathSeparator}copies';
    final settings = core.defaultCopySettings().copyWith(speed: SpeedMode.fast, obeyRobots: false);
    ProjectInfo project(int id) => state.projects.firstWhere((p) => p.id == id);

    // ---- copy the garden site
    final garden = await state.create(name: 'Garden', urls: '$base/', copySettings: settings, folder: folder);
    await _until(tester, () => project(garden.id).state == ProjectState.complete, what: 'the first copy');
    expect(project(garden.id).pages, 3);

    // ---- the Pages tab: lists the pages, then searches them
    await tester.tap(find.text('Pages (3)'));
    await tester.pump(const Duration(seconds: 1));
    expect(find.text('Roses'), findsOneWidget);
    expect(find.text('Tulips'), findsOneWidget);
    await tester.enterText(find.widgetWithText(TextField, 'Search the words of this copy’s pages'), 'watering');
    await _until(tester, () => find.text('Tulips').evaluate().isEmpty, what: 'the page search');
    expect(find.text('Roses'), findsOneWidget);

    // ---- search every copy from the sidebar
    await tester.enterText(find.widgetWithText(TextField, 'Search all copies and articles'), 'tulip');
    await _until(tester, () => find.textContaining('mention “tulip”').evaluate().isNotEmpty, what: 'search results');
    expect(find.text('Search your copies'), findsOneWidget);
    expect(find.text('Tulips'), findsOneWidget);
    expect(find.text('Garden'), findsWidgets);
    // Picking a copy ends the search.
    state.select(garden.id);
    await tester.pump(const Duration(seconds: 1));
    expect(find.text('Search your copies'), findsNothing);

    // ---- the site changes; Update; the Changes tab and "What changed"
    pages['/roses.html'] = _page('Roses', '<p>Roses need eight hours of sun and deep watering twice a week.</p>');
    await tester.tap(find.widgetWithText(OutlinedButton, 'Update'));
    await tester.pump(const Duration(seconds: 1));
    await _until(tester, () => project(garden.id).state == ProjectState.complete && !state.isRunning(project(garden.id)),
        what: 'the update');
    await tester.tap(find.text('Changes'));
    await _until(tester, () => find.text('What changed').evaluate().isNotEmpty, what: 'the change list');
    expect(find.text('Changed: 1'), findsOneWidget);
    expect(find.text('Before'), findsOneWidget);
    await tester.tap(find.text('What changed'));
    await _until(tester, () => find.text('1 words added').evaluate().isNotEmpty, what: 'the word changes');
    expect(find.text('1 words removed'), findsOneWidget);
    expect(find.text('What changed: Roses'), findsOneWidget);
    await tester.tap(find.text('Close'));
    await tester.pump(const Duration(seconds: 1));

    // ---- a site built by scripts: the tip, then browser mode from the tip's button
    final bird = await state.create(name: 'Birds', urls: '$base/app/', copySettings: settings, folder: folder);
    await _until(tester, () => project(bird.id).state == ProjectState.complete, what: 'the script site copy');
    await _until(tester, () => state.details?.hint != null, what: 'the scripted-site tip');
    expect(find.text('Use browser mode'), findsOneWidget);
    expect(await core.searchCopies(query: 'hummingbird', limit: 10), isEmpty,
        reason: 'without a browser the words are only in the script');
    if (state.browser != null) {
      await tester.tap(find.text('Use browser mode'));
      await tester.pump(const Duration(seconds: 2));
      await _until(tester, () => project(bird.id).settings.renderScripts && !state.isRunning(project(bird.id)) &&
          project(bird.id).state == ProjectState.complete,
          seconds: 120, what: 'the browser-mode update');
      expect(find.text('Browser mode'), findsOneWidget, reason: 'the chip in the header');
      expect(find.text('Use browser mode'), findsNothing, reason: 'the tip is gone');
      final hits = await core.searchCopies(query: 'hummingbird', limit: 10);
      expect(hits.single.title, 'Bird app');
      final saved = File('${project(bird.id).folder}${Platform.pathSeparator}${hits.single.localPath.replaceAll('/', Platform.pathSeparator)}')
          .readAsStringSync();
      expect(saved, contains('1200 times a minute'));
      expect(saved, isNot(contains('<script')));
    }

    // ---- the copy form shows the new options
    await tester.tap(find.byTooltip('More'));
    await tester.pump(const Duration(seconds: 1));
    expect(find.text('Sign in to the site…'), findsOneWidget);
    expect(find.text('Export as web archive (WARC)…'), findsOneWidget);
    await tester.tapAt(const Offset(5, 5));
    await tester.pump(const Duration(seconds: 1));

    // ---- a web address copied elsewhere is offered
    state.clipboardOffer = 'https://example.org/docs/';
    state.search('');
    await tester.pump(const Duration(seconds: 1));
    expect(find.text('Web address copied'), findsOneWidget);
    expect(find.text('Save article'), findsOneWidget);
    await tester.tap(find.text('No thanks'));
    await tester.pump(const Duration(seconds: 1));
    expect(find.text('Web address copied'), findsNothing);

    // ---- settings: start with Windows (shown, not changed)
    await tester.tap(find.byTooltip('Settings'));
    await tester.pump(const Duration(seconds: 1));
    expect(find.text('Start Sitestow with Windows'), findsOneWidget);
    expect(find.text('Sitestow 1.2 · free software under the GPL-3.0'), findsOneWidget);
    await tester.tap(find.text('Cancel'));
    await tester.pump(const Duration(seconds: 1));

    await state.delete(garden.id, deleteFiles: true);
    await state.delete(bird.id, deleteFiles: true);
    await server.close(force: true);
  });
}
