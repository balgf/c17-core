use super::settings::{default_global_settings, GasRackEntry, GasUsageType, GlobalSettings};

pub fn default_configuration() -> GlobalSettings {
    default_global_settings()
}

pub fn ean50_deco_gas() -> GasRackEntry {
    GasRackEntry {
        id: "ean50_deco".to_string(),
        name: "EAN50 Deco".to_string(),
        f_o2: 0.5,
        f_he: 0.0,
        f_n2: 0.5,
        usage_type: GasUsageType::Deco,
        switch_depth_meter: 21.0,
        max_operating_depth_meter: 21.0,
        is_diluent: false,
        is_bailout: false,
        tank_volume_liter: None,
        start_pressure_bar: None,
    }
}

pub fn trimix_12_65_bottom_gas() -> GasRackEntry {
    GasRackEntry {
        id: "cyl_default_01".to_string(),
        name: "Tx12/65".to_string(),
        f_o2: 0.12,
        f_he: 0.65,
        f_n2: 0.23,
        usage_type: GasUsageType::Bottom,
        switch_depth_meter: 0.0,
        max_operating_depth_meter: 70.0,
        is_diluent: true,
        is_bailout: false,
        tank_volume_liter: None,
        start_pressure_bar: None,
    }
}

pub fn trimix_18_45_bailout_gas() -> GasRackEntry {
    GasRackEntry {
        id: "bailout_tx18_45".to_string(),
        name: "Tx18/45 Bailout".to_string(),
        f_o2: 0.18,
        f_he: 0.45,
        f_n2: 0.37,
        usage_type: GasUsageType::Bottom,
        switch_depth_meter: 0.0,
        max_operating_depth_meter: 65.0,
        is_diluent: false,
        is_bailout: true,
        tank_volume_liter: None,
        start_pressure_bar: None,
    }
}

pub fn ean50_bailout_gas() -> GasRackEntry {
    GasRackEntry {
        id: "bailout_ean50".to_string(),
        name: "Nx50 Bailout".to_string(),
        f_o2: 0.5,
        f_he: 0.0,
        f_n2: 0.5,
        usage_type: GasUsageType::Deco,
        switch_depth_meter: 21.0,
        max_operating_depth_meter: 21.0,
        is_diluent: false,
        is_bailout: true,
        tank_volume_liter: None,
        start_pressure_bar: None,
    }
}

pub fn oxygen_deco_gas() -> GasRackEntry {
    GasRackEntry {
        id: "oxygen_deco".to_string(),
        name: "Oxygen".to_string(),
        f_o2: 1.0,
        f_he: 0.0,
        f_n2: 0.0,
        usage_type: GasUsageType::Deco,
        switch_depth_meter: 6.0,
        max_operating_depth_meter: 6.0,
        is_diluent: false,
        is_bailout: false,
        tank_volume_liter: None,
        start_pressure_bar: None,
    }
}

pub fn ean32_travel_gas() -> GasRackEntry {
    GasRackEntry {
        id: "ean32_travel".to_string(),
        name: "EAN32 Travel".to_string(),
        f_o2: 0.32,
        f_he: 0.0,
        f_n2: 0.68,
        usage_type: GasUsageType::Travel,
        switch_depth_meter: 30.0,
        max_operating_depth_meter: 30.0,
        is_diluent: false,
        is_bailout: false,
        tank_volume_liter: None,
        start_pressure_bar: None,
    }
}

pub fn trimix_18_45_bottom_gas() -> GasRackEntry {
    GasRackEntry {
        id: "cyl_tx18_45".to_string(),
        name: "Tx18/45".to_string(),
        f_o2: 0.18,
        f_he: 0.45,
        f_n2: 0.37,
        usage_type: GasUsageType::Bottom,
        switch_depth_meter: 0.0,
        max_operating_depth_meter: 65.0,
        is_diluent: true,
        is_bailout: false,
        tank_volume_liter: None,
        start_pressure_bar: None,
    }
}

pub fn trimix_10_50_bottom_gas() -> GasRackEntry {
    GasRackEntry {
        id: "cyl_tx10_50".to_string(),
        name: "Tx10/50".to_string(),
        f_o2: 0.10,
        f_he: 0.50,
        f_n2: 0.40,
        usage_type: GasUsageType::Bottom,
        switch_depth_meter: 0.0,
        max_operating_depth_meter: 100.0,
        is_diluent: true,
        is_bailout: false,
        tank_volume_liter: None,
        start_pressure_bar: None,
    }
}

pub fn trimix_21_35_travel_gas() -> GasRackEntry {
    GasRackEntry {
        id: "tx21_35_travel".to_string(),
        name: "Tx21/35 Travel".to_string(),
        f_o2: 0.21,
        f_he: 0.35,
        f_n2: 0.44,
        usage_type: GasUsageType::Travel,
        switch_depth_meter: 40.0,
        max_operating_depth_meter: 50.0,
        is_diluent: false,
        is_bailout: false,
        tank_volume_liter: None,
        start_pressure_bar: None,
    }
}

pub fn oxygen_bailout_gas() -> GasRackEntry {
    GasRackEntry {
        id: "bailout_oxygen".to_string(),
        name: "O2 Bailout".to_string(),
        f_o2: 1.0,
        f_he: 0.0,
        f_n2: 0.0,
        usage_type: GasUsageType::Deco,
        switch_depth_meter: 6.0,
        max_operating_depth_meter: 6.0,
        is_diluent: false,
        is_bailout: true,
        tank_volume_liter: None,
        start_pressure_bar: None,
    }
}

pub fn assert_close(actual: f64, expected: f64, tolerance: f64) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "expected {expected}, got {actual}"
    );
}
