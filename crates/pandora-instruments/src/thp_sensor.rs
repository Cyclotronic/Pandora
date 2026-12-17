//! Re-exports canonical LAN THP environmental sensor types and polling helpers
//! from the shared `pandora-environmentals` crate for full backward compatibility.

pub use pandora_environmentals::sensors::{
    poll_lab_sensors_monitored, poll_thp_reading_monitored, query_lab_sensors, query_thp_reading,
    EnvCampaignSummary, EnvCampaignTracker, LabEnvReading, LabSensorsConfig, ThpReading,
    ThpSensorConfig,
};
