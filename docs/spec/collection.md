# Garbage collection traversal

r[gc.shared-data]
**Review.** During one collection, the marker must expand a shared persistent list or map only once for its storage identity. Distinct versions of a collection and distinct closures must each contribute their reachable references.
