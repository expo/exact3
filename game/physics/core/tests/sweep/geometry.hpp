// All scene coordinates on entry are exact conversions from the authored binary32.
// Half-space, edge and segment tests below operate in binary64.
#pragma once
#include <algorithm>
#include <array>
#include <cassert>
#include <cstdint>
#include <cmath>
#include <vector>
#include <limits>
constexpr double inf = std::numeric_limits<double>::infinity();
struct V {
    double x = 0, y = 0, z = 0;
    V operator+(V b) const { return {x + b.x, y + b.y, z + b.z}; }
    V operator-(V b) const { return {x - b.x, y - b.y, z - b.z}; }
    V operator*(double s) const { return {x * s, y * s, z * s}; }
    double dot(V b) const { return x * b.x + y * b.y + z * b.z; }
    V cross(V b) const { return {y * b.z - z * b.y, z * b.x - x * b.z, x * b.y - y * b.x}; }
    double sq() const { return dot(*this); }
    double len() const { return std::sqrt(sq()); }
    V unit() const { return *this * (1 / len()); }
    double operator[](int i) const { return i == 0 ? x : i == 1 ? y : z; }
};
static constexpr V ax[3] = {{1, 0, 0}, {0, 1, 0}, {0, 0, 1}};
struct Frame {
    V c{}, v[3] = {ax[0], ax[1], ax[2]};
    V rot(V p) const { return v[0] * p.x + v[1] * p.y + v[2] * p.z; }
    V inv(V p) const { return {v[0].dot(p), v[1].dot(p), v[2].dot(p)}; }
    V place(V p) const { return c + rot(p); }
    Frame compose(const Frame &l) const {
        return {place(l.c), {rot(l.v[0]), rot(l.v[1]), rot(l.v[2])}};
    }
};
using Pose = std::array<float, 7>;
inline Frame frame(const Pose &p) {
    const double w = p[3], x = p[4], y = p[5], z = p[6], s = 2 / (w * w + x * x + y * y + z * z);
    return {{p[0], p[1], p[2]},
            {{1 - s * (y * y + z * z), s * (x * y + z * w), s * (x * z - y * w)},
             {s * (x * y - z * w), 1 - s * (x * x + z * z), s * (y * z + x * w)},
             {s * (x * z + y * w), s * (y * z - x * w), 1 - s * (x * x + y * y)}}};
}
// A prism slope is a ratio of two stored binary32 dimensions: its square
// fits in binary64 even for the largest aspect ratio.
inline double prism_normal(double slope) { return std::sqrt(1. + slope * slope); }
struct Part {
    int kind;
    V h;
    Frame l;
    std::vector<V> ring;
};
struct Body {
    uint32_t id;
    Pose p;
    std::vector<Part> parts;
};
struct Plane {
    V n, p;
}; // inward normal
struct Poly {
    // Parallel edge directions are stored once. Edges reference the actual vertices.
    std::array<V, 48> pts, dirs;
    std::array<std::array<int, 2>, 72> edges;
    std::array<Plane, 26> faces;
    int nv = 0, nd = 0, ne = 0, nf = 0;
    void face(V n, V p) { faces[nf++] = {n, p}; }
    void edge(int i, int j) { edges[ne++] = {i, j}; }
};
#include "prism.hpp"
struct Solid {
    int kind;
    V h;
    Frame f;
    const std::vector<V> *ring = nullptr;
    bool round() const { return kind < 2; }
    V end(int s) const { return kind == 1 ? f.c + f.v[1] * (s * h.y) : f.c; }
    double radius() const { return round() ? h.x : 0; }
    // The inward offset of a triangular prism is another triangular prism.
    Poly poly(double erosion = 0) const {
        if (kind == 4)
            return extrude(*ring, h.y, f, erosion);
        Poly p;
        if (kind == 2) {
            const V d = h - V{erosion, erosion, erosion};
            if (std::min({d.x, d.y, d.z}) < 0)
                return p;
            for (int i = 0; i < 8; ++i)
                p.pts[p.nv++] =
                    f.place({(i & 1) ? d.x : -d.x, (i & 2) ? d.y : -d.y, (i & 4) ? d.z : -d.z});
            for (int j = 0; j < 3; ++j) {
                p.dirs[p.nd++] = f.v[j];
                p.face(f.v[j], f.c - f.v[j] * d[j]);
                p.face(f.v[j] * -1, f.c + f.v[j] * d[j]);
                for (int i = 0; i < 8; ++i)
                    if (!(i & (1 << j)))
                        p.edge(i, i | (1 << j));
            }
        } else {
            const double slope = 2 * h.y / h.x, norm = prism_normal(slope);
            const double top = h.y - erosion * norm, bottom = -h.y + erosion,
                         half = (top - bottom) / slope, z = h.z - erosion;
            if (half < 0 || z < 0)
                return p;
            for (int k : {-1, 1})
                for (V a : std::array<V, 3>{
                         {{-half, bottom, k * z}, {half, bottom, k * z}, {0, top, k * z}}})
                    p.pts[p.nv++] = f.place(a);
            for (int j = 0; j < 3; ++j) {
                int k = (j + 1) % 3;
                p.edge(j, k);
                p.edge(j + 3, k + 3);
                p.edge(j, j + 3);
                V d = (p.pts[k] - p.pts[j]).unit();
                p.dirs[p.nd++] = d;
                p.face(f.v[2].cross(d), p.pts[j]);
            }
            p.dirs[p.nd++] = f.v[2];
            p.face(f.v[2], p.pts[0]);
            p.face(f.v[2] * -1, p.pts[3]);
        }
        return p;
    }
    double inradius() const {
        if (round())
            return radius();
        if (kind == 4)
            return std::min(h.x, h.y);
        if (kind == 2)
            return std::min({h.x, h.y, h.z});
        return std::min(h.z, 2 * h.y / (1 + prism_normal(2 * h.y / h.x)));
    }
};
inline double segseg(V a, V b, V c, V d) {
    V e = b - a, f = d - c, r = a - c;
    double A = e.sq(), B = e.dot(f), C = f.sq(), D = e.dot(r), E = f.dot(r);
    auto pin = [](double x) { return std::clamp(x, 0., 1.); };
    double s = 0, t = 0;
    if (A == 0)
        t = C ? pin(E / C) : 0;
    else if (C == 0)
        s = pin(-D / A);
    else {
        // A cross product avoids cancellation for nearly parallel long segments.
        double den = e.cross(f).sq();
        s = den ? pin((B * E - C * D) / den) : 0;
        t = (B * s + E) / C;
        if (t < 0) {
            t = 0;
            s = pin(-D / A);
        } else if (t > 1) {
            t = 1;
            s = pin((B - D) / A);
        }
    }
    return (r + e * s - f * t).sq();
}
// Piecewise quadratic squared distance from a line segment to an oriented box.
inline double segbox(V p, V q, V h) {
    V d = q - p;
    std::array<double, 8> cuts{};
    int n = 1;
    cuts[0] = 0;
    cuts[n++] = 1;
    for (int i = 0; i < 3; ++i)
        if (d[i] != 0)
            for (double v : {-h[i], h[i]}) {
                double t = (v - p[i]) / d[i];
                if (t > 0 && t < 1)
                    cuts[n++] = t;
            }
    std::sort(cuts.begin(), cuts.begin() + n);
    double best = inf;
    for (int k = 1; k < n; ++k) {
        double l = cuts[k - 1], r = cuts[k], m = (l + r) * .5, B = 0, A = 0;
        for (int i = 0; i < 3; ++i) {
            double v = p[i] + m * d[i], face = v < -h[i] ? -h[i] : h[i];
            if (std::abs(v) > h[i]) {
                A += d[i] * d[i];
                B += d[i] * (p[i] - face);
            }
        }
        double t = A ? std::clamp(-B / A, l, r) : l;
        double sum = 0;
        for (int i = 0; i < 3; ++i) {
            double err = std::max(std::abs(p[i] + t * d[i]) - h[i], 0.);
            sum += err * err;
        }
        best = std::min(best, sum);
    }
    return best;
}
// Least distance to a closed convex polyhedron. A closest pair lies on
// an edge or projects normally into a face. Clip each such projection to
// that face's polygon, including the parallel-segment case.
inline double segpoly(V a, V b, const Poly &p) {
    if (!p.nv)
        return inf;
    V v = b - a;
    double lo = 0, hi = 1;
    for (int k = 0; k < p.nf; ++k) {
        auto [n, q] = p.faces[k];
        double c = n.dot(a - q), dv = n.dot(v);
        if (dv > 0)
            lo = std::max(lo, -c / dv);
        else if (dv < 0)
            hi = std::min(hi, -c / dv);
        else if (c < 0) {
            lo = 2;
            break;
        }
    }
    if (lo <= hi)
        return 0;
    double best = inf;
    for (int k = 0; k < p.ne; ++k) {
        auto [i, j] = p.edges[k];
        best = std::min(best, segseg(a, b, p.pts[i], p.pts[j]));
    }
    for (int k = 0; k < p.nf; ++k) {
        auto [n, q] = p.faces[k];
        double c = n.dot(a - q), dv = n.dot(v);
        V ap = a - n * c, vp = v - n * dv;
        lo = 0;
        hi = 1;
        for (int j = 0; j < p.nf && lo <= hi; ++j)
            if (j != k) {
                auto [u, r] = p.faces[j];
                double old = u.dot(ap - r), s = u.dot(vp);
                if (s > 0)
                    lo = std::max(lo, -old / s);
                else if (s < 0)
                    hi = std::min(hi, -old / s);
                else if (old < 0)
                    lo = 2;
            }
        if (lo <= hi) {
            double t = dv ? std::clamp(-c / dv, lo, hi) : lo;
            best = std::min(best, (c + dv * t) * (c + dv * t));
        }
    }
    return best;
}
// Signed separating-axis margin. A negative answer proves disjointness.
// The translation placing an entire shape outside uses both endpoint differences.
inline double polys(const Poly &p, const Poly &q, bool early = false) {
    if (!p.nv || !q.nv)
        return -inf;
    double best = inf;
    auto axis = [&](V n) {
        double ss = n.sq();
        if (ss == 0)
            return;
        double l = inf, h = -inf, u = inf, v = -inf;
        V origin = p.pts[0];
        for (int i = 0; i < p.nv; ++i) {
            double a = n.dot(p.pts[i] - origin);
            l = std::min(l, a);
            h = std::max(h, a);
        }
        for (int i = 0; i < q.nv; ++i) {
            double a = n.dot(q.pts[i] - origin);
            u = std::min(u, a);
            v = std::max(v, a);
        }
        best = std::min(best, std::min(h - u, v - l) / std::sqrt(ss));
    };
    for (int i = 0; i < p.nf && !(early && best < 0); ++i)
        axis(p.faces[i].n);
    for (int i = 0; i < q.nf && !(early && best < 0); ++i)
        axis(q.faces[i].n);
    for (int i = 0; i < p.nd && !(early && best < 0); ++i)
        for (int j = 0; j < q.nd; ++j)
            axis(p.dirs[i].cross(q.dirs[j]));
    return best;
}
inline double boxes(const Solid &a, const Solid &b, double ea = 0, double eb = 0) {
    V ah = a.h - V{ea, ea, ea}, bh = b.h - V{eb, eb, eb};
    if (std::min({ah.x, ah.y, ah.z, bh.x, bh.y, bh.z}) < 0)
        return -inf;
    double best = inf;
    V delta = a.f.c - b.f.c;
    auto axis = [&](V n) {
        const double nn = n.sq();
        if (nn == 0)
            return;
        double d = -std::abs(n.dot(delta));
        for (int j = 0; j < 3; ++j)
            d += ah[j] * std::abs(n.dot(a.f.v[j])) + bh[j] * std::abs(n.dot(b.f.v[j]));
        best = std::min(best, d / std::sqrt(nn));
    };
    for (auto n : a.f.v)
        axis(n);
    for (auto n : b.f.v)
        axis(n);
    for (auto n : a.f.v)
        for (auto m : b.f.v)
            axis(n.cross(m));
    return best;
}
inline double pair_margin(const Solid &a, const Solid &b, double ea = 0, double eb = 0) {
    if (ea > a.inradius() || eb > b.inradius())
        return -inf;
    if (a.kind == 2 && b.kind == 2)
        return boxes(a, b, ea, eb);
    if (a.round() && b.round())
        return a.radius() + b.radius() - ea - eb -
               std::sqrt(segseg(a.end(-1), a.end(1), b.end(-1), b.end(1)));
    if (b.round())
        return pair_margin(b, a, eb, ea);
    if (a.round()) {
        double d;
        if (b.kind == 2)
            d = segbox(b.f.inv(a.end(-1) - b.f.c), b.f.inv(a.end(1) - b.f.c), b.h - V{eb, eb, eb});
        else
            d = segpoly(a.end(-1), a.end(1), b.poly(eb));
        return a.radius() - ea - std::sqrt(d);
    }
    return polys(a.poly(ea), b.poly(eb), true);
}
inline double polymaxdepth(const Solid &a, const Solid &b, double d, double threshold) {
    // Intersection with either inward parallel body is exactly the statement
    // that some common material point is deeper than the specified distance.
    auto penetrates = [&](double t) {
        return pair_margin(a, b, t, 0) >= 0 || pair_margin(a, b, 0, t) >= 0;
    };
    if (d <= 0)
        return d;
    double lo = 0, hi = std::max(a.inradius(), b.inradius());
    if (d > threshold && penetrates(threshold))
        lo = threshold;
    else if (d < std::min(a.inradius(), b.inradius()) && (a.round() || b.round()))
        return d;
    else if (!penetrates(threshold))
        return std::min(d, threshold);
    if (hi < lo)
        return hi;
    for (int i = 0; i < 45; ++i) {
        double mid = (lo + hi) * .5;
        if (penetrates(mid))
            lo = mid;
        else
            hi = mid;
    }
    return lo;
}
