CREATE TABLE operations_node_streams (
    node_id text PRIMARY KEY REFERENCES operations_nodes(node_id) ON DELETE CASCADE,
    connections bigint NOT NULL CHECK (connections >= 0),
    accounts bigint CHECK (accounts >= 0),
    peak bigint CHECK (peak >= 0),
    CHECK ((accounts IS NULL) = (peak IS NULL))
);
