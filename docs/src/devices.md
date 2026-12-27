# Your devices

Your weather station, your controller and the weather services you use are all under <kbd>Settings</kbd>, **Devices**.

<figure><a href="img/devices.png"><img src="img/devices.png" alt="The Devices page with weather sources and a controller, each with its state and last report"></a><figcaption>Each row shows the state of a device and how old its last report is.</figcaption></figure>

The page has three views:

- **Your devices**: your own weather sources and controllers. Each row has a switch and <kbd>Edit</kbd>.
- **Weather services**: the online services you can use, in the groups **Set up**, **Free in your region**, **Needs a key** and **Other regions**. [Extra forecast models](forecast.md#extra-forecast-models) are at the end.
- **Reading priority**: which device or service gives each reading, and which gives the forecast. [Which source is used](sources.md).

## Add a device

1. On **Your devices**, press <kbd>Add a device</kbd>.
2. Choose **Weather source** or **Controller**, or **Scan the network** to look for a weather gateway.
3. Enter the address, or the login or key of the service.
4. Use the test, if the window has one, and save. LocalSky connects to it at once.

The new row says **On**, with a last report a few minutes old at most. If the scan finds nothing, the device may be on another network; enter its address by hand.

## Weather sources

A weather source brings current readings, a forecast, or both. When two sources give the same reading, the one higher in **Reading priority** is used and the other waits. Waiting is not a fault.

A rain gauge that starts its daily total at a set time, such as 09:00, needs that time. [A gauge that resets at a set time](sources.md#a-gauge-that-resets-at-a-set-time).

## Controllers

The controller opens the valves. Check the **Controller station** of every zone after you add one; a similar name is not enough.

A controller that is switched off keeps its row, and its zones are not watered until you switch it on. If one of its zones is watering, that run ends first. [Controllers](controllers.md).

A controller that does not answer says **Offline**, and since when. **Unknown** means that LocalSky has not asked it yet, for example in the first seconds after a start.

## Soil probes

Add the gateway first and wait for a reading on the <kbd>Sensors</kbd> page. Then choose the probe in the zone. A gateway that is on does not prove that every probe reports. [Connect a soil probe](first-soil-sensor.md).

## When something does not connect

Open the row's **Technical details**. They name what failed, with an [error code](source-errors.md). To take a device away, see [Remove a device](removing-devices.md).
