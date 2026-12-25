/// 口味模型：多维标签上的 Thompson Sampling（Python 版 `services/taste.py` 的纯 Dart 移植）。
library;

import 'dart:math' as math;

import 'tags.dart';

class TagTaste {
  TagTaste(this.alpha, this.beta);
  double alpha;
  double beta;
  double get mean => alpha / (alpha + beta);
}

const double priorStrength = 2.0;
const double baseAlpha = 1.0;
const double baseBeta = 1.0;
const double likeWeight = 1.0;
const double dislikeWeight = 1.6;

const Map<String, double> compositeWeights = <String, double>{
  'douban': 0.6,
  'qidian': 0.3,
  'qq': 0.25,
  'zlib': 0.15,
};

/// Gamma(shape, 1) 采样（Marsaglia-Tsang），用于 Beta 分布采样。
double _gamma(double shape, math.Random rng) {
  if (shape < 1.0) {
    final double u = rng.nextDouble().clamp(1e-12, 1.0);
    return _gamma(shape + 1.0, rng) * math.pow(u, 1.0 / shape);
  }
  final double d = shape - 1.0 / 3.0;
  final double c = 1.0 / math.sqrt(9.0 * d);
  while (true) {
    double x;
    double v;
    do {
      final double u1 = rng.nextDouble().clamp(1e-12, 1.0);
      final double u2 = rng.nextDouble().clamp(1e-12, 1.0);
      x = math.sqrt(-2.0 * math.log(u1)) * math.cos(2.0 * math.pi * u2);
      v = 1.0 + c * x;
    } while (v <= 0);
    v = v * v * v;
    final double u = rng.nextDouble();
    if (u < 1.0 - 0.0331 * x * x * x * x) return d * v;
    if (math.log(u) < 0.5 * x * x + d * (1.0 - v + math.log(v))) return d * v;
  }
}

double _betaSample(double alpha, double beta, math.Random rng) {
  final double a = math.max(alpha, 0.01);
  final double b = math.max(beta, 0.01);
  final double x = _gamma(a, rng);
  final double y = _gamma(b, rng);
  if (x + y <= 0) return 0.5;
  return x / (x + y);
}

class TasteModel {
  final Map<String, TagTaste> _taste = <String, TagTaste>{};

  Map<String, TagTaste> get entries => _taste;

  void load(List<dynamic> rows) {
    _taste.clear();
    for (final dynamic raw in rows) {
      if (raw is! Map) continue;
      final String key = '${raw['tag_key'] ?? ''}';
      if (key.isEmpty) continue;
      _taste[key] = TagTaste(
        (raw['alpha'] is num) ? (raw['alpha'] as num).toDouble() : 1.0,
        (raw['beta'] is num) ? (raw['beta'] as num).toDouble() : 1.0,
      );
    }
  }

  List<Map<String, dynamic>> toJson() {
    return _taste.entries
        .map((MapEntry<String, TagTaste> e) => <String, dynamic>{
              'tag_key': e.key, 'alpha': e.value.alpha, 'beta': e.value.beta,
            })
        .toList(growable: false);
  }

  void reset() => _taste.clear();

  TagTaste priorFor(String key, Map<String, double> prior) {
    final double share = prior[key] ?? 0.0;
    return TagTaste(baseAlpha + priorStrength * share, baseBeta);
  }

  TagTaste _resolve(String key, Map<String, double>? prior) {
    return _taste[key] ?? priorFor(key, prior ?? const <String, double>{});
  }

  double scoreTags(List<dynamic> tags, {Map<String, double>? prior, math.Random? rng}) {
    if (tags.isEmpty) return 0.5;
    final math.Random random = rng ?? math.Random();
    double totalWeight = 0;
    double acc = 0;
    for (final dynamic raw in tags) {
      final String dim = '${raw.dim}';
      final String tag = '${raw.tag}';
      final double weight = (raw.weight as num).toDouble();
      final TagTaste t = _resolve('$dim:$tag', prior);
      final double sampled = _betaSample(t.alpha, t.beta, random);
      acc += sampled * weight;
      totalWeight += weight;
    }
    return totalWeight > 0 ? acc / totalWeight : 0.5;
  }

  double expectedTags(List<dynamic> tags, {Map<String, double>? prior}) {
    if (tags.isEmpty) return 0.5;
    double totalWeight = 0;
    double acc = 0;
    for (final dynamic raw in tags) {
      final String dim = '${raw.dim}';
      final String tag = '${raw.tag}';
      final double weight = (raw.weight as num).toDouble();
      final TagTaste t = _resolve('$dim:$tag', prior);
      acc += t.mean * weight;
      totalWeight += weight;
    }
    return totalWeight > 0 ? acc / totalWeight : 0.5;
  }

  int update(List<dynamic> tags, bool liked) {
    if (tags.isEmpty) return 0;
    final double weight = liked ? likeWeight : dislikeWeight;
    int updated = 0;
    for (final dynamic raw in tags) {
      final String key = '${raw.dim}:${raw.tag}';
      final double tagWeight = (raw.weight as num).toDouble();
      final double delta = weight * tagWeight;
      // 与 Python 一致：没有记录时从先验 (baseAlpha, baseBeta) 起算
      final bool exists = _taste.containsKey(key);
      final TagTaste current = _taste[key] ?? TagTaste(baseAlpha, baseBeta);
      final double prevAlpha = exists ? current.alpha : baseAlpha;
      final double prevBeta = exists ? current.beta : baseBeta;
      _taste[key] = TagTaste(
        prevAlpha + (liked ? delta : 0.0),
        prevBeta + (liked ? 0.0 : delta),
      );
      updated++;
    }
    return updated;
  }

  Map<String, double> bias({double minSamples = 0.3}) {
    final List<MapEntry<String, double>> out = <MapEntry<String, double>>[];
    _taste.forEach((String key, TagTaste t) {
      final double observed = (t.alpha - baseAlpha) + (t.beta - baseBeta);
      if (observed < minSamples) return;
      out.add(MapEntry<String, double>(key, t.mean));
    });
    out.sort((MapEntry<String, double> a, MapEntry<String, double> b) =>
        (b.value - 0.5).abs().compareTo((a.value - 0.5).abs()));
    return <String, double>{for (final MapEntry<String, double> e in out) e.key: e.value};
  }

  Map<String, double> libraryPrior(List<Map<String, dynamic>> catalog) {
    final Map<String, double> counts = <String, double>{};
    int total = 0;
    for (final Map<String, dynamic> row in catalog) {
      final String title = cleanTitle(row);
      if (title.isEmpty) continue;
      total++;
      for (final TagWeight t in tagBook(title, author: '${row['author'] ?? ''}', category: '${row['category'] ?? ''}')) {
        counts[t.key] = (counts[t.key] ?? 0) + 1.0;
      }
    }
    if (total == 0) return <String, double>{};
    return <String, double>{for (final MapEntry<String, double> e in counts.entries) e.key: e.value / total};
  }

  static String cleanTitle(Map<String, dynamic> row) => (row['title'] ?? '').toString().trim();

  List<Map<String, dynamic>> get cacheEntries => toJson();
}

double compositeScore(List<dynamic>? ratings) {
  double total = 0;
  double weightSum = 0;
  for (final dynamic raw in ratings ?? const <dynamic>[]) {
    if (raw is! Map) continue;
    final double score = (raw['score'] is num) ? (raw['score'] as num).toDouble() : 0.0;
    if (score <= 0) continue;
    final double weight = compositeWeights['${raw['source'] ?? ''}'] ?? 0.0;
    if (weight <= 0) continue;
    total += score * weight;
    weightSum += weight;
  }
  if (weightSum <= 0) return 0.0;
  return double.parse((total / weightSum).toStringAsFixed(2));
}
