// Clip the authored ring against each inward-offset side before extruding the
// two caps. All tests use the actual rounded corners of the cylinder recipe.
#pragma once
inline Poly extrude(const std::vector<V> &ring, double height, Frame frame, double erosion) {
    Poly p;
    height -= erosion;
    if (height < 0)
        return p;
    std::vector<V> outline = ring;
    for (size_t i = 0; erosion > 0 && i < ring.size() && !outline.empty(); ++i) {
        V a = ring[i], b = ring[(i + 1) % ring.size()];
        V inward = (b - a).cross(ax[1]).unit();
        std::vector<V> cut;
        for (size_t j = 0; j < outline.size(); ++j) {
            V u = outline[j], v = outline[(j + 1) % outline.size()];
            double du = inward.dot(u - a) - erosion, dv = inward.dot(v - a) - erosion;
            if (du >= 0)
                cut.push_back(u);
            if (du * dv < 0)
                cut.push_back(u + (v - u) * (du / (du - dv)));
        }
        outline.swap(cut);
    }
    int n = int(outline.size());
    if (n < 3)
        return p;
    assert(n <= 24);
    for (double y : {-height, height})
        for (V v : outline)
            p.pts[p.nv++] = frame.place({v.x, y, v.z});
    for (int i = 0; i < n; ++i) {
        int j = (i + 1) % n;
        V d = frame.rot((outline[j] - outline[i]).unit());
        p.dirs[p.nd++] = d;
        p.face(d.cross(frame.v[1]), p.pts[i]);
        p.edge(i, j);
        p.edge(i + n, j + n);
        p.edge(i, i + n);
    }
    p.dirs[p.nd++] = frame.v[1];
    p.face(frame.v[1], p.pts[0]);
    p.face(frame.v[1] * -1, p.pts[n]);
    return p;
}
