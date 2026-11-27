//! Checks of runs as lists of parts (LLP 1172.026.004.002.000 K1 to K3), each with the
//! seeds it refuses. Jobs run on rows held in memory and are compared with a model that
//! merges whole runs; the table's pages are kept in memory and counted.
mod fills;
mod jobs;
mod layout;
mod model;
mod tables;
