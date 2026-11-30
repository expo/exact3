#include <cstdint>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <iomanip>
#include <iostream>
#include <sstream>
#include <map>
#include <set>
#include <string>
#include <tuple>
#include "terrain.hpp"
#include "crosspoint.hpp"
using namespace std;
const double slop = double(.005f);
struct Scene {
    vector<Body> bodies;
    vector<Region> ground;
    explicit Scene(string p) {
        ifstream in(p);
        if (!in)
            throw runtime_error("missing geometry");
        vector<Tri> tri;
        string tag;
        while (in >> tag) {
            if (tag == "S") {
                Body b;
                in >> b.id;
                for (auto &v : b.p)
                    in >> v;
                bodies.push_back(b);
            } else if (tag == "G") {
                Part g;
                Pose q;
                in >> g.kind >> g.h.x >> g.h.y >> g.h.z;
                g.h = {float(g.h.x), float(g.h.y), float(g.h.z)};
                for (auto &v : q)
                    in >> v;
                g.l = frame(q);
                bodies.back().parts.push_back(g);
            } else if (tag == "R") {
                auto &ring = bodies.back().parts.back().ring;
                float x, z;
                in >> x >> z;
                ring.push_back({x, 0, z});
            } else if (tag == "T") {
                Tri t;
                for (auto &v : t) {
                    float x, y, z;
                    in >> x >> y >> z;
                    v = {x, y, z};
                }
                tri.push_back(t);
            } else
                throw runtime_error("invalid geometry");
        }
        for (const auto &body : bodies)
            for (const auto &part : body.parts)
                if (part.kind == 4 && part.ring.size() != 24)
                    throw runtime_error("a cylinder needs 24 ring vertices");
        ground = regions(tri);
    }
};
#include "prescribed.hpp"
struct Observation {
    uint32_t tick = 0, sub = 0, k = 0;
    double time = 0;
};
struct Peak {
    double value = 0;
    Observation at{};
    int pair = -1;
    void see(double v, Observation pos, int id) {
        if (v > value) {
            value = v;
            at = pos;
            pair = id;
        }
    }
};
struct Track {
    bool active = false, initial = true;
    double last = -inf, start = 0;
};
struct Report {
    Scene scene;
    vector<vector<Pose>> history;
    vector<Observation> observations;
    bool trackPoint = false;
    vector<Pose> prev;
    bool initial = true;
    vector<Track> track;
    Peak volum, terrain, interior, raw, excess;
    int firstBadTick = -1, firstBadSub = -1, firstBadK = -1;
    double maxClearGap = 0;

    using Site = tuple<int,uint32_t,uint32_t>;
    vector<Site> clearHolds;
    struct Stop { float time; uint32_t peer; Pose root, owner; };
    map<Site, Stop> adjacentBlock;
    map<uint32_t, pair<uint32_t,float>> riders;
    set<Site> unproved;
    // Prescribed pairs a tick accepted uncertified at an exhausted budget,
    // and the bodies attached to one of them in that tick, which follow its
    // path.
    set<Site> uncertain;
    set<pair<int,uint32_t>> following;
    explicit Report(const string &p) : scene(p) {}
    // Whether body `i`'s pair with the ground, which belongs to the root
    // without parts of its own, was accepted uncertified in this tick.
    bool ground_uncertain(int tick, size_t i) const {
        if (following.count({tick, scene.bodies[i].id})) return true;
        for (auto &g : scene.bodies)
            if (g.parts.empty()) {
                auto [low, high] = minmax(g.id, scene.bodies[i].id);
                if (uncertain.count(Site{tick, low, high})) return true;
            }
        return false;
    }
    void update(double d, int key, Observation o, bool init) {
        if (key >= (int)track.size())
            track.resize(key + 1);
        auto &t = track[key];
        if (init)
            t.start = std::max(0., d);
        // Only an admitted placement establishes the slop guarantee.
        if (d <= slop)
            t.initial = false;
        double debt = std::max(0., d - (t.initial ? std::max(slop, t.start) : slop));
        excess.see(debt, o, key);
        if (firstBadTick < 0 && debt > 4.66e-10) {
            firstBadTick = o.tick;
            firstBadSub = o.sub;
            firstBadK = o.k;
        }
    }
    // A paid attachment travels with its owner. Verify the rigid offset and
    // the actual corners of the translation grid in that owner's frame.
    bool live_stop(size_t i, const vector<Pose> &poses, const Stop &stop, bool held) const {
        auto peer = find_if(scene.bodies.begin(), scene.bodies.end(),
                            [&](const Body &b) { return b.id == stop.peer; });
        if (peer == scene.bodies.end()) return false;
        const auto &peer_pose = poses[peer - scene.bodies.begin()];
        if (held && poses[i] == stop.root && peer_pose == stop.owner) return true;
        auto rider = riders.find(scene.bodies[i].id);
        if (rider == riders.end() || rider->second.second != stop.time) return false;
        if (rider->second.first != stop.peer) {
            auto carrier = riders.find(stop.peer);
            if (carrier == riders.end() || carrier->second.first != rider->second.first ||
                carrier->second.second > stop.time) return false;
        }
        auto owner = frame(stop.owner), now = frame(peer_pose), root = frame(stop.root);
        auto ideal = now.place(owner.inv(root.c - owner.c));
        double xyz[] = {ideal.x, ideal.y, ideal.z};
        for (int j = 0; j < 3; ++j) {
            float near = float(xyz[j]);
            float other = nextafterf(near, xyz[j] < near ? -INFINITY : xyz[j] > near ? INFINITY : near);
            if (poses[i][j] != near && poses[i][j] != other) return false;
        }
        const auto &parts = scene.bodies[i].parts;
        if (parts.size() == 1 && parts[0].kind == 0 && parts[0].l.c.sq() == 0.) return true;
        auto actual = frame(poses[i]);
        for (int j = 0; j < 3; ++j)
            if ((actual.v[j] - now.rot(owner.inv(root.v[j]))).sq() > 1e-11) return false;
        return true;
    }
    void see(const vector<Pose> &poses, Observation o, const vector<bool> &held) {
        if (!adjacentBlock.empty()) for (size_t i=0; i<poses.size(); ++i) {
            Site site{o.tick, o.sub, scene.bodies[i].id};
            auto stop = adjacentBlock.find(site);
            if (stop != adjacentBlock.end() && o.time > stop->second.time &&
                !live_stop(i, poses, stop->second, held[i]))
                adjacentBlock.erase(stop);
        }
        if (poses == prev && !initial && none_of(held.begin(), held.end(), [](bool h){return h;}))
            return;
        if (trackPoint) {
            history.push_back(poses);
            observations.push_back(o);
        }
        prev = poses;
        vector<vector<Solid>> solids;
        for (size_t b = 0; b < scene.bodies.size(); ++b) {
            Frame f = frame(poses[b]);
            solids.emplace_back();
            for (auto &p : scene.bodies[b].parts)
                solids.back().push_back({p.kind, p.h, f.compose(p.l), &p.ring});
        }
        int key = 0;
        vector<double> gaps(held.size(), inf);
        for (size_t i = 0; i < solids.size(); ++i) {
            for (size_t j = i + 1; j < solids.size(); ++j) {
                for (auto &a : solids[i])
                    for (auto &b : solids[j]) {
                        double m = pair_margin(a, b);
                        if (held[i] || held[j]) {
                            double gap = -m;
                            if (gap > 0 && !a.round() && !b.round()) {
                                auto pa = a.poly(), pb = b.poly();
                                gap = inf;
                                for (auto [p,q] : {pair{&pa,&pb}, pair{&pb,&pa}})
                                    for (int k = 0; k < p->ne; ++k) {
                                        auto [u,v] = p->edges[k];
                                        gap = min(gap, sqrt(segpoly(p->pts[u],p->pts[v],*q)));
                                    }
                            }
                            gaps[i] = min(gaps[i], gap);
                            gaps[j] = min(gaps[j], gap);
                        }
                        double d = m;
                        if (m > 0) {
                            // Above slop, compute maximum depth in either solid, rather than
                            // treating the separating-axis estimate as a material witness.
                            bool coreInside =
                                (a.round() && m >= a.radius()) || (b.round() && m >= b.radius());
                            bool bothPoly = !a.round() && !b.round();
                            if (a.round() && b.round())
                                d = min(m, max(a.radius(), b.radius()));
                            else if (coreInside || bothPoly) {
                                auto penetrates = [&](double t) {
                                    return pair_margin(a, b, t, 0) >= 0 ||
                                           pair_margin(a, b, 0, t) >= 0;
                                };
                                double threshold = initial ? 0. : min(volum.value, slop);
                                if (coreInside || m > threshold) {
                                    if (penetrates(threshold)) {
                                        double lo = threshold, hi = max(a.inradius(), b.inradius());
                                        if (!coreInside)
                                            hi = min(hi, m);
                                        // Finding a new peak or a slop violation needs the material
                                        // depth.
                                        for (int n = 0; n < 44; ++n) {
                                            double mid = (lo + hi) * .5;
                                            if (penetrates(mid))
                                                lo = mid;
                                            else
                                                hi = mid;
                                        }
                                        d = lo;
                                    } else
                                        d = 0;
                                }
                            }
                        }
                        volum.see(d, o, key);
                        auto [low, high] = minmax(scene.bodies[i].id, scene.bodies[j].id);
                        if (!uncertain.count(Site{o.tick, low, high}) &&
                            !following.count({o.tick, low}) && !following.count({o.tick, high}))
                            update(d, key, o, initial);
                        ++key;
                    }
            }
            const bool loose = ground_uncertain(o.tick, i);
            for (auto &s : solids[i])
                for (auto &r : scene.ground) {
                    if ((int)track.size() <= key)
                        track.resize(key + 1);
                    auto &state = track[key];
                    double u = s.round() ? round_under(s, r) : poly_under(s.poly(), r);
                    raw.see(u, o, key);
                    // Preserve a front encounter as the centre passes below the plane.
                    // Release the obligation when the entire footprint leaves the patch.
                    if (!std::isfinite(u))
                        state.active = false;
                    else if (u <= slop)
                        state.active = true;
                    else if (initial)
                        state.active = (s.f.c - r.pts[0]).dot(r.n) > 0;
                    // On re-entry entirely from the rear, reserve the face's one-sidedness.
                    const bool front = state.active;
                    double inside = -inf;
                    if (s.round())
                        inside = s.radius() - segregion(s.end(-1), s.end(1), r);
                    else if (u >= 0 && contains_surface(s.poly(), r)) {
                        inside = 0;
                        double lo = 0, hi = std::min(s.inradius(), u);
                        // Zero-width slivers cannot invalidate the directional test above.
                        double test = std::min(hi, interior.value);
                        if (hi > 0 && contains_surface(s.poly(test), r)) {
                            lo = test;
                            for (int n = 0; n < 36; ++n) {
                                double m = (lo + hi) * .5;
                                if (contains_surface(s.poly(m), r))
                                    lo = m;
                                else
                                    hi = m;
                            }
                        }
                        inside = lo;
                    }
                    if (held[i]) {
                        double gap = -inside;
                        if (!s.round() && !contains_surface(s.poly(), r)) {
                            gap = inf;
                            auto poly = s.poly();
                            for (int j = 0; j < poly.ne; ++j) {
                                auto [a,b] = poly.edges[j];
                                gap = min(gap, segregion(poly.pts[a],poly.pts[b],r));
                            }
                            for (size_t j = 0; j < r.pts.size(); ++j)
                                gap = min(gap, sqrt(segpoly(r.pts[j],r.pts[(j+1)%r.pts.size()],poly)));
                        }
                        gaps[i] = min(gaps[i],gap);
                    }
                    interior.see(inside, o, key);
                    if (front) {
                        terrain.see(u, o, key);
                    }
                    if (!loose)
                        update(front ? std::max(inside, u) : -inf, key, o, initial);
                    state.last = u;
                    ++key;
                }
        }
        for(size_t i=0;i<held.size();++i) {
            if (!held[i] || gaps[i] <= slop + 4.66e-10) continue;
            auto id = scene.bodies[i].id;
            if (following.count({o.tick, id})) continue;
            maxClearGap = max(maxClearGap, gaps[i]);
            Site site{o.tick, o.sub, id};
            clearHolds.push_back(site);
            auto stop = adjacentBlock.find(site);
            if (stop == adjacentBlock.end() || o.time < stop->second.time ||
                !live_stop(i, poses, stop->second, true))
                unproved.insert(site);
        }
        initial = false;
    }
};
struct Reader {
    ifstream f;
    Reader(string path) : f(path, ios::binary) {
        if (!f)
            throw runtime_error("missing trajectory");
    }
    template <class T> T take() {
        T x;
        if (!f.read((char *)&x, sizeof x))
            throw runtime_error("short record");
        return x;
    }
};
// A clear hold can be the last representable placement. Require a
// material witness beyond the band at the immediately following clock.
static void grid_stop(Reader &in, Report &r, int tick) {
    auto sub = in.take<uint32_t>(), a = in.take<uint32_t>(), b = in.take<uint32_t>();
    float t = in.take<float>(), next = in.take<float>();
    if (next != std::nextafter(t, std::numeric_limits<float>::infinity()))
        throw runtime_error("nonadjacent clock");
    auto parts = [&](uint32_t id) -> const vector<Part>& {
        for (const auto &body : r.scene.bodies) if (body.id == id) return body.parts;
        throw runtime_error("unknown grid root");
    };
    Pose start[2];
    bool clear = true, blocked = false;
    for (int k=0; k<2; ++k) {
        Pose p = in.take<Pose>(), q = in.take<Pose>();
        if (k == 0) { start[0] = p; start[1] = q; }
        auto lo = frame(p), hi = frame(q);
        for (const auto &p : parts(a)) for (const auto &q : parts(b)) {
            Solid s{p.kind,p.h,lo.compose(p.l)}, z{q.kind,q.h,hi.compose(q.l)};
            if (k == 0) clear &= pair_margin(s,z) < -slop;
            else blocked |= pair_margin(s,z,slop+4.66e-10,0) > 0 ||
                            pair_margin(s,z,0,slop+4.66e-10) > 0;
        }
    }
    for (int j=0; j<2; ++j) {
        Report::Site site{tick, sub, j ? b : a};
        if (clear && blocked) r.adjacentBlock[site] = {t, j ? a : b, start[j], start[1-j]};
        else r.adjacentBlock.erase(site);
    }
}
// A body can enter across the rim while already straddling the plane. In
// that case the lowest point can come from behind. Follow a single point
// whose passage through the open front is directly witnessed.
static void material_crossing(Report &r) {
    auto z = crosspoint(r.history,r.scene.bodies,r.scene.ground);
    if (z.deepest > slop + 4.66e-10) {
        const auto &region = r.scene.ground[z.facet];
        const auto &part = r.scene.bodies[z.body].parts[z.part];
        int key = 0;
        for (int i = 0; i <= z.body; ++i) {
            for (size_t j = i + 1; j < r.scene.bodies.size(); ++j)
                key += r.scene.bodies[i].parts.size() * r.scene.bodies[j].parts.size();
            if (i < z.body)
                key += r.scene.bodies[i].parts.size() * r.scene.ground.size();
        }
        key += z.part * r.scene.ground.size() + z.facet;
        for (size_t k = z.before + 1; k < r.history.size(); ++k) {
            const auto &poses = r.history[k];
            auto at = r.observations[k];
            V point = frame(poses[z.body]).compose(part.l).place(z.material);
            double depth = (region.pts[0] - point).dot(region.n);
            if (!region.inside(point) || (k > size_t(z.after) && depth < 0))
                break;
            if (depth > z.deepest) {
                z.deepest = depth;
                z.world1 = point;
                z.h1 = -depth;
                z.after = k;
            }
            if (r.ground_uncertain(at.tick, z.body))
                continue;
            r.terrain.see(depth, at, key);
            r.excess.see(depth - slop, at, key);
            if (depth > slop + 4.66e-10 && r.firstBadTick < 0) {
                r.firstBadTick = at.tick;
                r.firstBadSub = at.sub;
                r.firstBadK = at.k;
            }
        }
    }
}
void run(const string &stem, bool second = false) {
    Report r(stem + ".geo");
    r.trackPoint |= second;
    Reader b(stem + ".bin");
    vector<Pose> poses;
    for (auto &x : r.scene.bodies)
        poses.push_back(x.p);
    vector<streampos> accepted;
    vector<streampos> trial;
    while (b.f.peek() != EOF) {
        streampos at = b.f.tellg();
        uint32_t tag = b.take<uint32_t>();
        if (tag == 3) {
            trial.clear();
            continue;
        }
        if (tag == 2) {
            b.f.seekg(28 * poses.size(), ios::cur);
            accepted.insert(accepted.end(), trial.begin(), trial.end());
            accepted.push_back(at);
            trial.clear();
        } else if (tag == 6) {
            trial.push_back(at);
            b.f.seekg(12, ios::cur);
        } else if (tag == 7) {
            trial.push_back(at);
            b.f.seekg(8, ios::cur);
        } else if (tag == 5) {
            trial.push_back(at);
            b.f.seekg(5*4 + 4*28, ios::cur);
        } else if (tag == 1 || tag == 4) {
            b.take<uint32_t>();
            trial.push_back(at);
            b.f.seekg(12, ios::cur);
            for (size_t i = 0; i < poses.size(); ++i) {
                if (tag==1) b.take<uint32_t>();
                auto n = b.take<uint32_t>();
                b.f.seekg((tag==1?32ULL:36ULL)*n, ios::cur);
            }
        } else
            throw runtime_error("bad flight on index");
    }
    b.f.clear();
    Observation o{};
    const vector<bool> moving(poses.size(), false);
    r.see(poses,o,moving);
    for (auto offset : accepted) {
        b.f.seekg(offset);
        auto tag = b.take<uint32_t>();
        if (tag == 6) {
            auto root=b.take<uint32_t>(), owner=b.take<uint32_t>();
            r.riders[root]={owner,b.take<float>()};
            for (auto &[tick, low, high] : r.uncertain)
                if (tick == o.tick && (low == owner || high == owner))
                    r.following.insert({o.tick, root});
            continue;
        }
        if (tag == 5) { grid_stop(b,r,o.tick); continue; }
        if (tag == 7) {
            auto low = b.take<uint32_t>(), high = b.take<uint32_t>();
            r.uncertain.insert(Report::Site{o.tick, low, high});
            continue;
        }
        if (tag == 2) {
            for (auto &p : poses)
                p = b.take<Pose>();
            r.see(poses, o, moving);
            ++o.tick;
            continue;
        }
        if (tag != 1 && tag != 4)
            throw runtime_error("bad flight");
        auto sub = b.take<uint32_t>();
        float start = b.take<float>(), end = b.take<float>();
        auto n = b.take<uint32_t>();
        if (n != (end > start ? 256u : 0u)) throw runtime_error("incomplete flight");
        vector<bool> held(poses.size());
        vector<array<bool,257>> status(poses.size());
        vector<array<Pose, 257>> samples(poses.size());
        vector<bool> changed(n + 1, false);
        changed[0] = true;
        for (size_t i = 0; i < poses.size(); ++i) {
            bool active = tag == 1 && b.take<uint32_t>() != 0;
            auto count = b.take<uint32_t>();
            uint32_t k = 0;
            Pose p = poses[i];
            for (uint32_t j = 0; j < count; ++j) {
                uint32_t next = b.take<uint32_t>();
                if (next > n)
                    throw runtime_error("bad sample");
                while (k < next) { status[i][k]=active; samples[i][k++] = p; }
                if (tag==4) active=b.take<uint32_t>()!=0;
                p = b.take<Pose>();
                changed[next] = true;
            }
            while (k <= n) { status[i][k]=active; samples[i][k++] = p; }
        }
        o.sub = sub;
        for (uint32_t k = 0; k <= n; ++k)
            if (changed[k] || k == n) {
                for (size_t j = 0; j < poses.size(); ++j) {
                    poses[j] = samples[j][k];
                    held[j] = end>start && status[j][k];
                }
                o.k = k;
                o.time = start + (end - start) * (n ? double(k) / n : 0);
                r.see(poses, o, held);
            }
        r.riders.clear();
    }
    if (!r.trackPoint && r.raw.value > slop && r.interior.value > 0 && r.excess.value <= 4.66e-10)
        return run(stem,true);
    if (r.trackPoint) material_crossing(r);
    sort(r.clearHolds.begin(), r.clearHolds.end());
    auto end = unique(r.clearHolds.begin(), r.clearHolds.end());
    cout << setprecision(numeric_limits<double>::max_digits10) << stem << " " << o.tick << " " << r.excess.value << " "
         << r.firstBadTick << " " << r.firstBadSub << " " << r.firstBadK << " "
         << distance(r.clearHolds.begin(),end) << " " << r.maxClearGap << " ";
    if (r.clearHolds.begin() == end) cout << "-";
    for (auto it = r.clearHolds.begin(); it != end; ++it) {
        auto [tick, sub, body] = *it;
        if (it != r.clearHolds.begin()) cout << ",";
        cout << tick << "/" << sub << "/" << body;
        if (!r.unproved.count(*it)) cout << "@grid";
    }
    cout << (wrongful_refusal(r.scene, stem) ? " refused" : "") << "\n";
}
int main(int argc, char **argv) {
    for (int i=1; i<argc; ++i)
        try { run(argv[i]); }
        catch(const exception &e) { cerr << argv[i] << " " << e.what() << "\n"; return 1; }
}
