CREATE TABLE federation_instance_key (
    singleton BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (singleton),
    private_key TEXT NOT NULL,
    public_key TEXT NOT NULL
);
