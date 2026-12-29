import 'dart:io';

/// Handing things to the other Stow apps. This file is the same in each of them.
///
/// `reelstow://add?url=`, `sitestow://save?url=`, `findstow://search?q=` and
/// `homestow://add?title=&from=&text=&link=` (to put something in a project).
File _program(String app) => File(
    '${Platform.environment['LOCALAPPDATA']}\\Programs\\$app\\${app.toLowerCase()}.exe');

bool hasStowApp(String app) => _program(app).existsSync();

/// The link that asks an app for something. Long texts are cut short.
String stowLink(String start, Map<String, String> values) {
  final query = [
    for (final e in values.entries)
      if (e.value.trim().isNotEmpty)
        '${e.key}=${Uri.encodeComponent(String.fromCharCodes(e.value.trim().runes.take(1500)))}'
  ];
  return '$start?${query.join('&')}';
}

/// Gives a link to an app, which comes forward. Returns what went wrong, if anything did.
Future<String?> sendToStow(String app, String link) async {
  final exe = _program(app);
  if (!exe.existsSync()) return '$app isn\'t installed on this computer.';
  try {
    await Process.start(exe.path, [link],
        workingDirectory: exe.parent.path, mode: ProcessStartMode.detached);
    return null;
  } on ProcessException catch (e) {
    return '$app didn\'t open: ${e.message}';
  }
}

Future<String?> saveToSitestow(String url) =>
    sendToStow('Sitestow', stowLink('sitestow://save', {'url': url}));
Future<String?> getWithReelstow(String url) =>
    sendToStow('Reelstow', stowLink('reelstow://add', {'url': url}));

/// Findstow looks for every word it is given, so a long selection is cut short.
Future<String?> findEverywhere(String words) => sendToStow(
    'Findstow',
    stowLink('findstow://search',
        {'q': words.replaceAll('"', ' ').trim().split(RegExp(r'\s+')).take(8).join(' ')}));

Future<String?> addToProject(
        {required String title, required String from, required String link, String text = ''}) =>
    sendToStow('Homestow',
        stowLink('homestow://add', {'title': title, 'from': from, 'text': text, 'link': link}));

/// The value of [name] in a link such as `sitestow://save?url=…`, when it is one.
String? stowValue(String link, String start, String name) {
  final uri = Uri.tryParse(link.trim());
  if (uri == null || '${uri.scheme}://${uri.host}' != start) return null;
  try {
    final v = uri.queryParameters[name]?.trim() ?? '';
    return v.isEmpty ? null : v;
  } on FormatException {
    return null;
  }
}

/// A web address, and nothing else that could be opened.
bool isWebLink(String s) {
  final uri = Uri.tryParse(s.trim());
  return uri != null && (uri.scheme == 'http' || uri.scheme == 'https') && uri.host.contains('.');
}

/// Whether a web address is of a video or sound, for Reelstow, more likely than of an article.
bool isVideoLink(String s) {
  final uri = Uri.tryParse(s.trim());
  if (uri == null || !isWebLink(s)) return false;
  final host = uri.host.toLowerCase(), path = uri.path.toLowerCase();
  bool on(String site) => host == site || host.endsWith('.$site');
  if (on('youtu.be') || on('soundcloud.com') || on('dailymotion.com') || on('twitch.tv')) {
    return path.length > 1;
  }
  if (on('youtube.com')) {
    return RegExp(r'^/(watch|shorts/|playlist|live/|embed/|@|channel/|c/)').hasMatch(path);
  }
  if (on('vimeo.com')) return RegExp(r'/\d+').hasMatch(path);
  if (on('tiktok.com')) return path.contains('/video/') || host.startsWith('vm.');
  if (on('facebook.com')) return path.startsWith('/watch') || path.contains('/videos/');
  if (on('instagram.com')) return path.startsWith('/reel');
  return RegExp(r'\.(mp4|webm|mkv|mov|mp3|m4a|ogg|opus|flac|wav)$').hasMatch(path);
}
