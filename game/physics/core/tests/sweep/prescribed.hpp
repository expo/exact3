// Place a prescribed root at equal divisions of its shortest rotation.
// Repeated quaternion bisection gives exact half angles without trigonometry.
struct RequiredPath {
    Pose start, target;
    using Q = std::array<double,4>;
    std::array<Q,1025> rotation;
    RequiredPath(Pose p, Pose q) : start(p), target(q) {
        auto unit = [](Q v) {
            double norm = 0;
            for (double x : v) norm += x*x;
            for (auto &x : v) x /= std::sqrt(norm);
            return v;
        };
        for (int j = 0; j < 4; ++j) {
            rotation.front()[j] = p[j+3];
            rotation.back()[j] = q[j+3];
        }
        rotation.front() = unit(rotation.front());
        rotation.back() = unit(rotation.back());
        double dot = 0;
        for (int j = 0; j < 4; ++j) dot += rotation.front()[j]*rotation.back()[j];
        if (dot < 0) for (auto &v : rotation.back()) v = -v;
        for (int stride = 1024; stride > 1; stride /= 2)
            for (int k = 0; k < 1024; k += stride) {
                Q middle;
                for (int j=0; j<4; ++j) middle[j] = rotation[k][j]+rotation[k+stride][j];
                rotation[k+stride/2] = unit(middle);
            }
    }
    Frame at(double t) const {
        Pose p;
        for (int j = 0; j < 3; ++j)
            p[j] = float(double(start[j]) + (double(target[j])-start[j])*t);
        double k = t*1024;
        int i = std::min(int(k),1023);
        for (int j=0; j<4; ++j)
            p[j+3] = float(rotation[i][j] + (k-i)*(rotation[i+1][j]-rotation[i][j]));
        return frame(p);
    }
};

static bool wrongful_refusal(const Scene &scene, const string &stem) {
    ifstream in(stem + ".path");
    int a, b;
    if (!(in >> a >> b) || a < 0) return false;
    vector<Pose> targets(scene.bodies.size());
    vector<int> kinds(targets.size());
    for (size_t i = 0; i < targets.size(); ++i) {
        in >> kinds[i];
        for (auto &v : targets[i]) in >> v;
    }
    auto index = [&](int id) {
        auto it = find_if(scene.bodies.begin(), scene.bodies.end(),
                          [=](auto &r) { return r.id == uint32_t(id); });
        if (it == scene.bodies.end()) throw runtime_error("unknown prescribed root");
        return size_t(it - scene.bodies.begin());
    };
    const auto i = index(a), j = index(b);
    if (kinds[i] == 2 || kinds[j] == 2) return false;
    RequiredPath low(scene.bodies[i].p, targets[i]), high(scene.bodies[j].p, targets[j]);
    auto debt = [&](double t) {
        auto parts = [&](size_t root, const Frame &f) {
            vector<Solid> solids;
            for (auto &g : scene.bodies[root].parts)
                solids.push_back({g.kind, g.h, f.compose(g.l)});
            return solids;
        };
        auto first = parts(i,low.at(t)), second = parts(j,high.at(t));
        double excess = -inf;
        for (const auto &s : first)
            for (const auto &u : second) {
                double allowed = min(slop, max(s.inradius(), u.inradius()));
                excess = max(excess, pair_margin(s, u) - allowed);
            }
        if (first.empty() || second.empty())
            for (const auto &s : first.empty() ? second : first)
                for (const auto &r : scene.ground) {
                    double depth = s.round() ? round_under(s, r) : poly_under(s.poly(), r);
                    excess = max(excess, depth - min(slop, s.inradius()));
                }
        return excess;
    };
    const double tolerance = 4.66e-10;
    double prev = -inf, last = debt(0.);
    if (last > tolerance) return false;
    for (int k = 1; k <= 1024; ++k) {
        double next = debt(k/1024.);
        if (next > tolerance) return false;
        // A thin slab can pass the other's centre between adjacent samples.
        // Refine each local maximum of signed depth before calling a refusal wrong.
        if (k > 1 && last >= next && last >= prev && (last > next || last > prev)) {
            double l = (k-2)/1024., h = k/1024.;
            for (int n = 0; n < 32; ++n) {
                double a = l+(h-l)/3, b = h-(h-l)/3;
                double da = debt(a), db = debt(b);
                if (max(da,db) > tolerance) return false;
                if (da <= db) l = a;
                if (db <= da) h = b;
            }
        }
        prev = last;
        last = next;
    }
    return true;
}
