// A positive result supplies a single material point, transported unchanged
// through consecutive observed frames across the open front of one polygon.
#pragma once
#include "terrain.hpp"
inline V ring_direction(int k) {
    constexpr double a = 0x1.87de2a6aea963p-2, b = 0x1.6a09e667f3bcdp-1,
                     c = 0x1.d906bcf328d46p-1;
    constexpr double sine[16] = {0, a, b, c, 1, c, b, a, 0, -a, -b, -c, -1, -c, -b, -a};
    return {sine[(k + 4) % 16], sine[k], 0};
}
struct Crossing {
    double deepest = 0;
    int body = -1, part = -1, facet = -1, before = -1, after = -1;
    V material{}, world0{}, world1{};
    double h0 = 0, h1 = 0;
};
inline std::vector<V> cut_plane(const Solid &s, const Region &r) {
    std::vector<V> q;
    if (!s.round()) {
        auto p = s.poly();
        q = r.pts;
        for (int j = 0; j < p.nf && !q.empty(); ++j) {
            std::vector<V> a;
            auto [n, b] = p.faces[j];
            for (size_t k = 0; k < q.size(); ++k) {
                V x = q[k], y = q[(k + 1) % q.size()];
                double u = (x - b).dot(n), v = (y - b).dot(n);
                if (u >= 0)
                    a.push_back(x);
                if (u * v < 0)
                    a.push_back(x + (y - x) * (u / (u - v)));
            }
            q = std::move(a);
        }
        auto a = q;
        if (!a.empty()) {
            V middle{};
            for (auto p : a)
                middle = middle + p;
            middle = middle * (1. / a.size());
            q.push_back(middle);
            for (size_t k = 0; k < a.size(); ++k) {
                q.push_back((a[k] + a[(k + 1) % a.size()]) * .5);
                q.push_back((middle + a[k]) * .5);
            }
        }
    } else {
        V a = s.end(-1), b = s.end(1), d = b - a;
        auto put = [&](V x) {
            double t = d.sq() ? std::clamp((x - a).dot(d) / d.sq(), 0., 1.) : 0.;
            if ((a + d * t - x).sq() <= s.radius() * s.radius() + 1e-15 && r.inside(x))
                q.push_back(x);
        };
        for (auto x : r.pts)
            put(x);
        for (int k = 0; k <= 16; ++k) {
            V c = a + d * (k / 16.);
            double h = (c - r.pts[0]).dot(r.n);
            V p = c - r.n * h;
            put(p);
            if (std::abs(h) > s.radius())
                continue;
            double rad = std::sqrt(std::max(0., s.radius() * s.radius() - h * h));
            V u = (r.pts[1] - r.pts[0]).unit(), v = r.n.cross(u);
            for (int l = 0; l < 16; ++l) {
                auto direction = ring_direction(l);
                put(p + (u * direction.x + v * direction.y) * rad * .98);
            }
            for (size_t j = 0; j < r.pts.size(); ++j) {
                V o = r.pts[j], e = r.pts[(j + 1) % r.pts.size()] - o;
                V edge = o + e * std::clamp((p - o).dot(e) / e.sq(), 0., 1.);
                put(edge);
                put(edge + r.in[j] * (rad * .01));
            }
        }
    }
    return q;
}
inline Crossing crosspoint(const std::vector<std::vector<Pose>> &hist,
                           const std::vector<Body> &bodies, const std::vector<Region> &regions) {
    Crossing best;
    for (size_t j = 0; j < bodies.size(); ++j)
        for (size_t pi = 0; pi < bodies[j].parts.size(); ++pi) {
            auto part = bodies[j].parts[pi];
            std::vector<Frame> f;
            for (auto &v : hist)
                f.push_back(frame(v[j]).compose(part.l));
            for (size_t gi = 0; gi < regions.size(); ++gi) {
                auto &r = regions[gi];
                for (size_t k = 1; k + 1 < f.size(); ++k) {
                    Solid s{part.kind, part.h, f[k], &part.ring};
                    if (s.round() && segregion(s.end(-1), s.end(1), r) > s.radius())
                        continue;
                    if (!s.round() && !contains_surface(s.poly(), r))
                        continue;
                    for (V x : cut_plane(s, r)) {
                        V local = f[k].inv(x - f[k].c);
                        // Find a strictly front-side sample immediately before and within the
                        // footprint.
                        size_t prev = k;
                        double h = 0;
                        while (prev > 0 && k - prev < 8) {
                            --prev;
                            V last = f[prev].place(local);
                            if (!r.inside(last))
                                break;
                            h = (last - r.pts[0]).dot(r.n);
                            if (std::abs(h) > 1e-10)
                                break;
                        }
                        if (h <= 1e-10 || !r.inside(f[prev].place(local)))
                            continue;
                        for (size_t next = k + 1; next < f.size() && next < k + 1024; ++next) {
                            V p = f[next].place(local);
                            double depth = (r.pts[0] - p).dot(r.n);
                            if (depth < -1e-10 || !r.inside(p))
                                break;
                            if (depth > best.deepest) {
                                best = {depth,     (int)j,    (int)pi, (int)gi,
                                        (int)prev, (int)next, local,   f[prev].place(local),
                                        p,         h,         -depth};
                            }
                            if (best.deepest > 0.006)
                                return best;
                        }
                    }
                }
            }
        }
    return best;
}
