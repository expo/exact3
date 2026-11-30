#pragma once
#include "geometry.hpp"
#include <tuple>
struct Region {
    std::vector<V> pts, in;
    V n;
    bool inside(V p) const {
        for (size_t j = 0; j < pts.size(); ++j)
            if ((p - pts[j]).dot(in[j]) < 0)
                return false;
        return true;
    }
    bool clip(V a, V b, double &lo, double &hi) const {
        for (size_t j = 0; j < pts.size(); ++j) {
            double c = (a - pts[j]).dot(in[j]), v = b.dot(in[j]);
            if (v > 0)
                lo = std::max(lo, -c / v);
            else if (v < 0)
                hi = std::min(hi, -c / v);
            else if (c < 0)
                return false;
            if (hi < lo)
                return false;
        }
        return true;
    }
};
using Tri = std::array<V, 3>;
static Region make_region(std::vector<V> pts, V n) {
    Region r{pts, {}, n};
    for (size_t j = 0; j < pts.size(); ++j)
        r.in.push_back(n.cross(pts[(j + 1) % pts.size()] - pts[j]).unit());
    return r;
}
// Merge only when the coplanar triangles tile their convex hull by area.
// The generated meshes are flat convex fans, grids, or two adjacent facets.
inline std::vector<Region> regions(const std::vector<Tri> &tris) {
    std::vector<std::vector<Tri>> groups;
    for (auto t : tris) {
        V n = (t[1] - t[0]).cross(t[2] - t[0]).unit();
        bool joined = false;
        for (auto &g : groups) {
            auto a = g[0];
            V u = (a[1] - a[0]).cross(a[2] - a[0]).unit();
            if (u.dot(n) > .99999999999999 && std::all_of(t.begin(), t.end(), [&](V v) {
                    return std::abs(u.dot(v - a[0])) < 1e-12;
                })) {
                g.push_back(t);
                joined = true;
                break;
            }
        }
        if (!joined)
            groups.push_back({t});
    }
    std::vector<Region> result;
    for (auto &g : groups) {
        V o = g[0][0], u = (g[0][1] - o).unit(), n = (g[0][1] - o).cross(g[0][2] - o).unit(),
          v = n.cross(u);
        if (g.size() == 1) {
            result.push_back(make_region({o, g[0][1], g[0][2]}, n));
            continue;
        }
        std::vector<V> a;
        double total = 0;
        for (auto t : g) {
            a.insert(a.end(), t.begin(), t.end());
            total += n.dot((t[1] - t[0]).cross(t[2] - t[0]));
        }
        auto xy = [&](V x) { return std::pair{(x - o).dot(u), (x - o).dot(v)}; };
        std::sort(a.begin(), a.end(), [&](V p, V q) { return xy(p) < xy(q); });
        a.erase(std::unique(a.begin(), a.end(), [](V p, V q) { return (p - q).sq() == 0; }),
                a.end());
        std::vector<V> h(2 * a.size());
        int k = 0;
        for (int i = 0; i < (int)a.size(); ++i) {
            while (k >= 2 && n.dot((h[k - 1] - h[k - 2]).cross(a[i] - h[k - 2])) <= 0)
                --k;
            h[k++] = a[i];
        }
        for (int i = (int)a.size() - 2, t = k + 1; i >= 0; --i) {
            while (k >= t && n.dot((h[k - 1] - h[k - 2]).cross(a[i] - h[k - 2])) <= 0)
                --k;
            h[k++] = a[i];
        }
        h.resize(k - 1);
        double area = 0;
        for (size_t i = 1; i + 1 < h.size(); ++i)
            area += n.dot((h[i] - h[0]).cross(h[i + 1] - h[0]));
        if (std::abs(area - total) <= 1e-12 * std::abs(total))
            result.push_back(make_region(h, n));
        else
            for (auto t : g)
                result.push_back(make_region({t[0], t[1], t[2]}, n));
    }
    return result;
}
inline double poly_under(const Poly &p, const Region &r) {
    double best = -inf;
    auto depth = [&](V x) { return (r.pts[0] - x).dot(r.n); };
    // Vertices, edge/prism-plane intersections, and prism-edge/face intersections.
    int lowest = 0;
    for (int i = 1; i < p.nv; ++i)
        if (depth(p.pts[i]) > depth(p.pts[lowest]))
            lowest = i;
    if (r.inside(p.pts[lowest]))
        return depth(p.pts[lowest]);
    for (int i = 0; i < p.ne; ++i) {
        auto [a, b] = p.edges[i];
        V v = p.pts[b] - p.pts[a];
        double l = 0, h = 1;
        if (r.clip(p.pts[a], v, l, h))
            best = std::max(best, std::max(depth(p.pts[a] + v * l), depth(p.pts[a] + v * h)));
    }
    for (V a : r.pts) {
        double l = -inf, h = inf;
        for (int k = 0; k < p.nf; ++k) {
            auto [n, q] = p.faces[k];
            double c = n.dot(a - q), dv = -n.dot(r.n);
            if (dv > 0)
                l = std::max(l, -c / dv);
            else if (dv < 0)
                h = std::min(h, -c / dv);
            else if (c < 0) {
                l = 1;
                h = 0;
                break;
            }
        }
        if (l <= h)
            best = std::max(best, h);
    }
    return best;
}
// Lowest point of a capsule over a finite polygon. Its core is a line.
// On a projected edge or vertex the circular section varies as the square
// root of a quadratic. Evaluate its unique maximum and interval endpoints.
inline double round_under(const Solid &s, const Region &r) {
    const V a = s.end(-1), v = s.end(1) - a, n = r.n, o = r.pts[0];
    double rad = s.radius();
    double h0 = (a - o).dot(n), hv = v.dot(n), best = -inf;
    V p = a - n * h0, d = v - n * hv;
    if (r.inside(hv < 0 ? p + d : p))
        return rad - std::min(h0, h0 + hv);
    double l = 0, h = 1;
    if (r.clip(p, d, l, h))
        best = rad - std::min(h0 + hv * l, h0 + hv * h);
    auto extremum = [&](V w, V z, double lo, double hi) {
        if (hi < lo)
            return;
        const double D = z.sq();
        double t;
        if (D == 0)
            t = hv < 0 ? hi : lo;
        else {
            double t0 = -w.dot(z) / D, R2 = rad * rad - (w + z * t0).sq();
            if (R2 < 0)
                return;
            t = std::clamp(t0 - hv * std::sqrt(R2 / D) / std::sqrt(D + hv * hv), lo, hi);
        }
        double cap = rad * rad - (w + z * t).sq();
        if (cap >= 0)
            best = std::max(best, std::sqrt(cap) - h0 - hv * t);
    };
    for (size_t j = 0; j < r.pts.size(); ++j) {
        V q = r.pts[j], edge = r.pts[(j + 1) % r.pts.size()] - q;
        double len = edge.len();
        V e = edge * (1 / len), w = p - q;
        extremum(w, d, 0, 1);
        double c = w.dot(e), dv = d.dot(e);
        l = 0;
        h = 1;
        if (dv) {
            double t0 = -c / dv, t1 = (len - c) / dv;
            l = std::max(l, std::min(t0, t1));
            h = std::min(h, std::max(t0, t1));
        } else if (c < 0 || c > len)
            continue;
        extremum(w - e * c, d - e * dv, l, h);
    }
    return best;
}
inline double segregion(V a, V b, const Region &r) {
    V v = b - a;
    double l = 0, h = 1, h0 = (a - r.pts[0]).dot(r.n), hv = v.dot(r.n), best = inf;
    if (r.clip(a, v, l, h)) {
        double t = hv ? std::clamp(-h0 / hv, l, h) : l;
        best = ((h0 + t * hv) * (h0 + t * hv));
    }
    for (size_t j = 0; j < r.pts.size(); ++j)
        best = std::min(best, segseg(a, b, r.pts[j], r.pts[(j + 1) % r.pts.size()]));
    return std::sqrt(best);
}
inline bool contains_surface(const Poly &p, const Region &r) {
    if (!p.nv)
        return false;
    std::vector<V> cut = r.pts, temp;
    for (int j = 0; j < p.nf && !cut.empty(); ++j) {
        auto [n, q] = p.faces[j];
        temp.clear();
        for (size_t k = 0; k < cut.size(); ++k) {
            V a = cut[k], b = cut[(k + 1) % cut.size()];
            double x = n.dot(a - q), y = n.dot(b - q);
            if (x >= 0)
                temp.push_back(a);
            if ((x > 0 && y < 0) || (x < 0 && y > 0))
                temp.push_back(a + (b - a) * (x / (x - y)));
        }
        std::swap(cut, temp);
    }
    return !cut.empty();
}
