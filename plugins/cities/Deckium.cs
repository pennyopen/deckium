using System;
using System.IO;
using Game;
using Game.City;
using Game.Modding;
using Game.SceneFlow;
using Game.Simulation;
using Newtonsoft.Json;
using UnityEngine;

namespace Deckium
{
    public sealed class Mod : IMod
    {
        public void OnLoad(UpdateSystem updates)
        {
            updates.UpdateAt<Dashboard>(SystemUpdatePhase.UIUpdate);
        }

        public void OnDispose() { }
    }

    // UIUpdate continues while the simulation is paused. All ECS access stays
    // on the game's main thread and is limited to four samples per second.
    public sealed partial class Dashboard : GameSystemBase
    {
        private string directory;
        private string session;
        private float nextSample;
        private float nextTraffic;
        private float resumeSpeed = 1;
        private bool warned;

        protected override void OnUpdate()
        {
            if (GameManager.instance.isGameLoading || GameManager.instance.gameMode != GameMode.Game)
            {
                session = null;
                return;
            }
            if (UnityEngine.Time.realtimeSinceStartup < nextSample) return;
            nextSample = UnityEngine.Time.realtimeSinceStartup + 0.25f;
            try
            {
                if (directory == null)
                {
                    directory = Path.Combine(Application.persistentDataPath, "ModsData", "Deckium");
                    Directory.CreateDirectory(directory);
                }
                var active = Path.Combine(directory, "active");
                if (!File.Exists(active) || (DateTime.UtcNow - File.GetLastWriteTimeUtc(active)).TotalSeconds > 5)
                {
                    nextSample += 0.75f;
                    return;
                }
                Sample();
            }
            catch (Exception e)
            {
                if (!warned) Debug.LogWarning("Deckium: " + e);
                warned = true;
            }
        }

        private void Sample()
        {
            var city = World.GetExistingSystemManaged<CitySystem>();
            if (city == null || !EntityManager.HasComponent<Population>(city.City)) return;
            if (session == null) session = Guid.NewGuid().ToString("N");
            var population = EntityManager.GetComponentData<Population>(city.City);
            var sim = World.GetExistingSystemManaged<SimulationSystem>();
            var budget = World.GetExistingSystemManaged<CityServiceBudgetSystem>();
            var power = World.GetExistingSystemManaged<ElectricityStatisticsSystem>();
            var water = World.GetExistingSystemManaged<WaterStatisticsSystem>();
            var traffic = World.GetExistingSystemManaged<TrafficFlowSystem>();
            if (UnityEngine.Time.realtimeSinceStartup >= nextTraffic)
            {
                nextTraffic = UnityEngine.Time.realtimeSinceStartup + 5;
                traffic.RefreshCityTrafficAverages();
            }
            var time = World.GetExistingSystemManaged<TimeSystem>();
            var config = World.GetExistingSystemManaged<CityConfigurationSystem>();
            if (sim.selectedSpeed > 0) resumeSpeed = sim.selectedSpeed;
            var command = Path.Combine(directory, "command");
            if (File.Exists(command))
            {
                var age = DateTime.UtcNow - File.GetLastWriteTimeUtc(command);
                var input = File.ReadAllText(command).Split(':');
                File.Delete(command);
                if (Application.isFocused && age.TotalSeconds >= -1 && age.TotalSeconds < 2 &&
                    input.Length == 2 && input[0] == session)
                {
                    switch (input[1])
                    {
                        case "toggle": sim.selectedSpeed = sim.selectedSpeed > 0 ? 0 : resumeSpeed; break;
                        case "slow": sim.selectedSpeed = 1; break;
                        case "normal": sim.selectedSpeed = 2; break;
                        case "fast": sim.selectedSpeed = 4; break;
                    }
                }
            }
            var json = JsonConvert.SerializeObject(new {
                session, city = config.cityName, clock = time.GetCurrentDateTime().ToString("HH:mm"),
                speed = sim.selectedSpeed, population = population.m_Population,
                happiness = population.m_AverageHappiness, money = city.moneyAmount,
                balance = budget.GetBalance(), income = budget.GetTotalIncome(), expenses = budget.GetTotalExpenses(),
                flow = traffic.cityAverageTrafficFlow, volume = traffic.cityAverageTrafficVolume,
                production = power.production, consumption = power.consumption,
                water = water.freshCapacity, water_use = water.freshConsumption
            });
            var file = Path.Combine(directory, "city.json");
            File.WriteAllText(file + ".tmp", json);
            if (File.Exists(file)) File.Replace(file + ".tmp", file, null);
            else File.Move(file + ".tmp", file);
        }
    }
}
