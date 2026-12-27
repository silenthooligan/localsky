# Location and time zone

LocalSky needs to know where your yard is: for the forecast, the sunrise and the clock.

## Set the location

1. Open <kbd>Settings</kbd>, **Location**.
2. Find your yard in one of these ways:
   - Type a street, town or landmark under **Find by address** and press Enter.
   - Press <kbd>Use my location</kbd>.
   - Press <kbd>Pick on map</kbd>, tap your yard, and drag the pin until it is right.
   - Type the **Latitude** and **Longitude**.
3. Check the coordinates and the **Elevation (m)**.
4. Leave **Timezone** blank to take it from the coordinates, or enter it.
5. Save.

The Weather page then shows the forecast for your yard. After a move, also check the start time of the next watering and your [restrictions](restrictions.md).

## When the search finds nothing

- Try the street or the landmark on its own.
- Add the ZIP or postal code.
- For a new street in the United States, include a house number. LocalSky then also asks the US Census Bureau.
- Copy the coordinates from the map app on your phone. That always works.

You can search 30 times a minute.

## When "Use my location" does not work

Browsers share the location only over HTTPS or on the computer that runs LocalSky, and only when you allow it. Inside Home Assistant, open LocalSky in its own tab first. Indoors the position can be off by tens of meters, so check it.

> [!NOTE]
> Searches and map pictures come from OpenStreetMap. LocalSky's server sends the search, not your browser. The map loads only while it is open.

## Places without a sunrise

Where the sun does not rise or set for weeks, LocalSky has no sunrise to plan for. Use a [fixed schedule](schedules.md) in that time.
